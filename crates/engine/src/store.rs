//! Larger data kept in a design's metadata. SolidCraft holds each tool key's
//! value to 64 KiB, so a blob is split over several keys, with an index key
//! listing the blobs kept (newest first).

use serde_json::{Map, Value, json};

/// Characters per chunk key (under the 64 KiB limit with room for JSON).
pub const CHUNK: usize = 60_000;

fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

fn chunk_key(index_key: &str, slot: &str, i: usize) -> String {
    format!("{index_key}-{slot}-{i}")
}

/// The metadata values that keep `data` under `name` (newest first, at most
/// `keep` blobs and `budget` characters in all; older ones are removed), to
/// pass to `document.metadata.set` as `values`.
pub fn put(meta: &Value, index_key: &str, name: &str, data: &str, keep: usize, budget: usize) -> Map<String, Value> {
    let mut list: Vec<Value> = meta[index_key]["entries"].as_array().cloned().unwrap_or_default();
    // A name kept before keeps its slot. A new name whose hash another name's slot already has
    // takes the next free one, so two names never share chunks.
    let own = list.iter().find(|e| e["name"].as_str() == Some(name)).and_then(|e| e["slot"].as_str()).map(String::from);
    let taken = |s: &str| list.iter().any(|e| e["slot"].as_str() == Some(s) && e["name"].as_str() != Some(name));
    let free = || (0..=list.len() as u32).map(|k| format!("{:08x}", fnv(name).wrapping_add(k))).find(|s| !taken(s));
    let slot = own.or_else(free).unwrap_or_else(|| format!("{:08x}", fnv(name)));
    let chunks = data.len().div_ceil(CHUNK).max(1);
    let mut values = Map::new();
    let drop = |e: &Value, from: usize, values: &mut Map<String, Value>| {
        let s = e["slot"].as_str().unwrap_or("");
        for i in from..e["chunks"].as_u64().unwrap_or(0) as usize {
            values.insert(chunk_key(index_key, s, i), Value::Null);
        }
    };
    // The same name: its chunks beyond the new count go.
    if let Some(old) = list.iter().find(|e| e["name"].as_str() == Some(name)) {
        drop(old, chunks, &mut values);
    }
    list.retain(|e| e["name"].as_str() != Some(name));
    list.insert(0, json!({ "name": name, "slot": slot, "chunks": chunks, "size": data.len() }));
    let mut total = 0;
    let mut kept = Vec::new();
    for (k, e) in list.into_iter().enumerate() {
        total += e["size"].as_u64().unwrap_or(0) as usize;
        if k == 0 || (k < keep && total <= budget) {
            kept.push(e);
        } else {
            drop(&e, 0, &mut values);
        }
    }
    for i in 0..chunks {
        let part = &data[(i * CHUNK).min(data.len())..((i + 1) * CHUNK).min(data.len())];
        values.insert(chunk_key(index_key, &slot, i), json!({ "z": part }));
    }
    values.insert(index_key.to_string(), json!({ "entries": kept }));
    values
}

/// Like `put`, but every other blob not named in `wanted` is removed first
/// (nothing needs it any more), so the budget goes to blobs in use.
pub fn put_wanted(meta: &Value, index_key: &str, name: &str, data: &str, wanted: &[String], budget: usize) -> Map<String, Value> {
    let mut pruned = meta.clone();
    let mut values = Map::new();
    if let Some(list) = meta[index_key]["entries"].as_array() {
        let keep: Vec<Value> = list
            .iter()
            .filter(|e| {
                let n = e["name"].as_str().unwrap_or("");
                let ok = n == name || wanted.iter().any(|w| w == n);
                if !ok {
                    let s = e["slot"].as_str().unwrap_or("");
                    for i in 0..e["chunks"].as_u64().unwrap_or(0) as usize {
                        values.insert(chunk_key(index_key, s, i), Value::Null);
                    }
                }
                ok
            })
            .cloned()
            .collect();
        pruned[index_key] = json!({ "entries": keep });
    }
    let more = put(&pruned, index_key, name, data, usize::MAX, budget);
    for (k, v) in more {
        values.insert(k, v);
    }
    values
}

/// Characters kept for each blob named in `names` (0 when it isn't kept).
pub fn sizes(meta: &Value, index_key: &str, names: &[String]) -> usize {
    meta[index_key]["entries"].as_array().map_or(0, |l| {
        l.iter().filter(|e| names.iter().any(|n| Some(n.as_str()) == e["name"].as_str())).map(|e| e["size"].as_u64().unwrap_or(0) as usize).sum()
    })
}

/// The blob kept under `name`, from the design's metadata.
pub fn get(meta: &Value, index_key: &str, name: &str) -> Option<String> {
    let e = meta[index_key]["entries"].as_array()?.iter().find(|e| e["name"].as_str() == Some(name))?;
    let slot = e["slot"].as_str()?;
    let mut out = String::new();
    for i in 0..e["chunks"].as_u64()? as usize {
        out.push_str(meta[chunk_key(index_key, slot, i)]["z"].as_str()?);
    }
    (out.len() as u64 == e["size"].as_u64()?).then_some(out)
}

/// The values that remove everything kept under `index_key`: its index and every chunk.
pub fn drop_all(meta: &Value, index_key: &str) -> Map<String, Value> {
    let mut values = Map::new();
    if meta.get(index_key).is_none() {
        return values;
    }
    for e in meta[index_key]["entries"].as_array().into_iter().flatten() {
        let s = e["slot"].as_str().unwrap_or("");
        for i in 0..e["chunks"].as_u64().unwrap_or(0) as usize {
            values.insert(chunk_key(index_key, s, i), Value::Null);
        }
    }
    values.insert(index_key.to_string(), Value::Null);
    values
}

/// Moves every blob kept under `from` to `to` (the copy under `to` wins where a name is in
/// both) and removes `from`. Returns the metadata as it will be and the values that make it so,
/// for `document.metadata.set` in one call: the total stays as it was, so the app's size limit
/// holds throughout.
pub fn migrate(meta: &Value, from: &str, to: &str) -> (Value, Map<String, Value>) {
    let mut after = meta.clone();
    let mut values = Map::new();
    let Some(list) = meta[from]["entries"].as_array() else { return (after, values) };
    // Oldest first, so the newest ends up first in `to`, as `put` keeps them.
    for e in list.iter().rev() {
        let Some(name) = e["name"].as_str() else { continue };
        if after[to]["entries"].as_array().is_some_and(|l| l.iter().any(|x| x["name"].as_str() == Some(name))) {
            continue;
        }
        if let Some(data) = get(meta, from, name) {
            let v = put(&after, to, name, &data, usize::MAX, usize::MAX);
            apply(&mut after, &v);
            values.extend(v);
        }
    }
    let gone = drop_all(meta, from);
    apply(&mut after, &gone);
    values.extend(gone);
    (after, values)
}

/// Apply `put`'s values to a metadata object, as the app does (for tests).
pub fn apply(meta: &mut Value, values: &Map<String, Value>) {
    if !meta.is_object() {
        *meta = json!({});
    }
    for (k, v) in values {
        if v.is_null() {
            if let Some(m) = meta.as_object_mut() {
                m.remove(k);
            }
        } else {
            meta[k] = v.clone();
        }
    }
}
