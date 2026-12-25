//! Built-in injectors. They double as examples for writing new ones.
//!
//! | Injector | Mixin | Handler descriptor |
//! |----------|-------|--------------------|
//! | [`Inject`] | `@Inject` | `([this] [args...])V`, `Z` when cancellable, or `([this] [args...] CallbackInfo)V` |
//! | [`ModifyReturnValue`] | MixinExtras `@ModifyReturnValue` | `(R [this] [args...])R` |
//! | [`Redirect`] | `@Redirect` | the replaced operation as a static call, plus `[this]` last |
//! | [`ModifyVariable`] | `@ModifyVariable` | `(T [this] [args...])T` |
//! | [`ModifyConstant`] | `@ModifyConstant` | `(T [this] [args...])T` |
//! | [`ModifyArg`] | `@ModifyArg` | `(T)T`, or all call arguments `(A...)T` |
//! | [`ModifyArgs`] | `@ModifyArgs` | `(A... [args...] [this])[Ljava/lang/Object;` |
//! | [`Overwrite`] | `@Overwrite` | `([this] args...)R` |
//! | [`WrapOperation`] | MixinExtras `@WrapOperation` | the wrapped operation's operands, `Operation`, `[this]` last |
//! | [`ModifyExpressionValue`] | MixinExtras `@ModifyExpressionValue` | `(T [this] [args...])T` |
//! | [`WrapWithCondition`] | MixinExtras `@WrapWithCondition` | the operation's operands, `[args...] [this]`, returns `Z` |
//! | [`ModifyReceiver`] | MixinExtras `@ModifyReceiver` | the operation's operands, `[args...] [this]`, returns the receiver |
//!
//! `[this]` is the target instance (absent in static methods or when
//! disabled), `[args...]` are the target method's parameters. Locals the
//! injection captures ([`Injection::local`](crate::Injection::local)) come
//! after all of these, whatever the injector.

mod inject;
mod modify_arg;
mod modify_args;
mod modify_constant;
mod modify_expression;
mod modify_receiver;
mod modify_return;
mod modify_variable;
mod operand;
mod overwrite;
mod redirect;
mod replacement;
mod wrap_operation;
mod wrap_with_condition;

pub use crate::local::{CapturedLocal, LocalSelector};
pub use inject::Inject;
pub use modify_arg::ModifyArg;
pub use modify_args::ModifyArgs;
pub use modify_constant::ModifyConstant;
pub use modify_expression::ModifyExpressionValue;
pub use modify_receiver::ModifyReceiver;
pub use modify_return::ModifyReturnValue;
pub use modify_variable::{LocalAccess, ModifyVariable};
pub(crate) use operand::{Operation, constructor_call, operation};
pub use overwrite::Overwrite;
pub use redirect::Redirect;
pub(crate) use replacement::{Replacement, apply as apply_replacements};
pub use wrap_operation::WrapOperation;
pub(crate) use wrap_operation::push_method_handle;
pub use wrap_with_condition::WrapWithCondition;
