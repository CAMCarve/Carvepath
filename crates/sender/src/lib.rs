//! carvepath-sender: feeds a G-code file to a GRBL laser (the xTool D1 Pro first).
//!
//! Plain Rust with no I/O of its own, so it is unit-tested natively:
//! - [`gcode`]: reading a program: the lines to send, its bounds and drawing, and checks
//!   (a router program sent to a laser is refused unless the person says otherwise).
//! - [`grbl`]: what the controller says back (`ok`, `error:N`, `ALARM:N`, status reports).
//! - [`stream`]: which line goes next, in send-and-wait or character-counting mode.
//! - [`machine`]: the connection loop over any [`machine::Port`], driven by commands and
//!   reporting events; the app runs it on a thread of its own.
//! - [`sim`]: a simulated GRBL laser, a [`machine::Port`] for tests and for trying the app
//!   without a machine.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unimplemented,
        clippy::todo
    )
)]

pub mod gcode;
pub mod grbl;
pub mod machine;
pub mod sim;
pub mod stream;
