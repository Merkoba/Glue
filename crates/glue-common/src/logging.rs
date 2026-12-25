//! The logger of the binaries: `<program>: <level>: <message>` on stderr,
//! with the level taken from `GLUE_LOG`.

use std::io::Write;

/// Writes records to stderr.
struct Logger {
    program: &'static str,
    /// Drop records of other crates.
    own_only: bool,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
            && (!self.own_only || metadata.target().starts_with("glue"))
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            // The one place that may print: this is where `log` ends up.
            // Not `eprintln!`, which panics when stderr cannot be written
            // to (whoever read the log is gone): a message that cannot be
            // told must not take the window manager or a locked screen down.
            let _ = writeln!(
                std::io::stderr(),
                "{}: {}: {}",
                self.program,
                record.level().as_str().to_lowercase(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

/// Install the logger. `GLUE_LOG` may be `debug`, `warn` or `error`; anything
/// else means `info`. With `own_only`, only messages of the glue crates are
/// printed, for programs whose libraries are chatty.
pub fn init(program: &'static str, own_only: bool) {
    let level = match std::env::var("GLUE_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("error") => log::LevelFilter::Error,
        Ok("warn") => log::LevelFilter::Warn,
        _ => log::LevelFilter::Info,
    };

    let logger: &'static Logger = Box::leak(Box::new(Logger { program, own_only }));
    let _ = log::set_logger(logger);
    log::set_max_level(level);
}
