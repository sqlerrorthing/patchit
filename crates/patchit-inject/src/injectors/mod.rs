//! Built-in injectors. They double as examples for writing new ones.
//!
//! | Injector | Mixin | Handler descriptor |
//! |----------|-------|--------------------|
//! | [`Inject`] | `@Inject` | `([this] [args...])V`, or `Z` (cancel?) when cancellable |
//! | [`ModifyReturnValue`] | MixinExtras `@ModifyReturnValue` | `(R [this] [args...])R` |
//! | [`Redirect`] | `@Redirect` | the replaced operation as a static call, plus `[this]` last |
//!
//! `[this]` is the target instance (absent in static methods or when
//! disabled), `[args...]` are the target method's parameters.

mod inject;
mod modify_return;
mod redirect;

pub use inject::Inject;
pub use modify_return::ModifyReturnValue;
pub use redirect::Redirect;
