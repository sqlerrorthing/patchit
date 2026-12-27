//! Where the events go: to stderr.

/// On Windows what most mods use. Its buffers in the JVM's threads do not
/// keep the DLL loaded.
#[cfg(windows)]
pub fn init() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .try_init();
}

/// `tracing_subscriber::fmt` has thread-locals with destructors, and glibc
/// keeps a library loaded until all threads with such are gone: `dlclose`
/// would do nothing. So one without.
#[cfg(not(windows))]
pub fn init() {
    // Fails if it was set before, by an earlier start of the same image.
    let _ = tracing::subscriber::set_global_default(plain::Stderr);
}

#[cfg(not(windows))]
mod plain {
    use std::fmt::{Debug, Write as _};
    use std::io::Write as _;

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    pub struct Stderr;

    struct Message(String);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            if field.name() == "message" {
                let _ = write!(self.0, "{value:?}");
            }
        }
    }

    impl Subscriber for Stderr {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            *metadata.level() <= Level::DEBUG
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}

        fn record_follows_from(&self, _: &Id, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut m = Message(String::new());
            event.record(&mut m);
            let _ = writeln!(std::io::stderr(), "{} {}", event.metadata().level(), m.0);
        }

        fn enter(&self, _: &Id) {}

        fn exit(&self, _: &Id) {}
    }
}
