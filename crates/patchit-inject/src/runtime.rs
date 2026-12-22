//! Runtime classes that injected code may use.
//!
//! Some injections need a Java object at the call site, e.g. the
//! `CallbackInfo` passed to an [`Inject`](crate::injectors::Inject) handler.
//! Such classes are generated here and must be defined **once per JVM, in
//! the bootstrap class loader** (JNI `DefineClass` with a `null` loader, or
//! a jar on `-Xbootclasspath/a`), so every class loader sees the same copy.
//! A transformation lists the ones the patched class needs in
//! [`TransformOutput::runtime_classes`](crate::TransformOutput).
//!
//! The classes mirror Mixin's `CallbackInfo` and `CallbackInfoReturnable`:
//!
//! ```java
//! public class CallbackInfo {
//!     public CallbackInfo(String id, boolean cancellable);
//!     public String getId();
//!     public boolean isCancellable();
//!     public boolean isCancelled();
//!     public void cancel();          // IllegalStateException if not cancellable
//! }
//! public class CallbackInfoReturnable extends CallbackInfo {
//!     public CallbackInfoReturnable(String id, boolean cancellable);
//!     public CallbackInfoReturnable(String id, boolean cancellable, Object returnValue);
//!     public Object getReturnValue();      // primitives are boxed
//!     public void setReturnValue(Object v); // also cancels
//! }
//! public final class Operation {           // for WrapOperation
//!     public static Operation of(MethodHandle original);
//!     // Passes `last` after the operands.
//!     public static Operation bind(MethodHandle handler, Object[] last);
//!     public static CallSite bootstrap(Lookup lookup, String name, MethodType type,
//!         MethodHandle bootstrap, String origName, MethodType origType, Object... args);
//!     public Object call(Object[] operands) throws Throwable; // boxed; null for void
//!     public MethodHandle getHandle();
//! }
//! ```

use patchit_classfile::{AccessFlags as A, ClassBuilder, Constant, Hierarchy, java_version};

use crate::transformer::GeneratedClass;

/// Internal name of `CallbackInfo`.
pub const CALLBACK_INFO: &str = "patchit/runtime/CallbackInfo";
/// Internal name of `CallbackInfoReturnable`.
pub const CALLBACK_INFO_RETURNABLE: &str = "patchit/runtime/CallbackInfoReturnable";
/// Internal name of `Operation` (see [`WrapOperation`](crate::injectors::WrapOperation)).
pub const OPERATION: &str = "patchit/runtime/Operation";

/// Descriptor of `Operation.bootstrap`, the bootstrap method of the
/// `invokedynamic` that yields the `Operation` of another `invokedynamic`:
/// its static arguments are the original bootstrap method, name, type and
/// static arguments.
pub(crate) const OPERATION_BOOTSTRAP: &str = "(Ljava/lang/invoke/MethodHandles$Lookup;\
    Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;\
    Ljava/lang/String;Ljava/lang/invoke/MethodType;[Ljava/lang/Object;)\
    Ljava/lang/invoke/CallSite;";

const STRING: &str = "Ljava/lang/String;";
const OBJECT: &str = "Ljava/lang/Object;";
const OBJECTS: &str = "[Ljava/lang/Object;";

/// Generates the class with this internal name, if it is a runtime class.
pub fn class(name: &str) -> Option<GeneratedClass> {
    let bytes = match name {
        CALLBACK_INFO => callback_info(),
        CALLBACK_INFO_RETURNABLE => callback_info_returnable(),
        OPERATION => operation(),
        _ => return None,
    };
    Some(GeneratedClass {
        name: name.to_owned(),
        bytes,
    })
}

/// All runtime classes, super classes first.
pub fn all() -> Vec<GeneratedClass> {
    [CALLBACK_INFO, CALLBACK_INFO_RETURNABLE, OPERATION]
        .into_iter()
        .filter_map(class)
        .collect()
}

fn callback_info() -> Vec<u8> {
    let ci = CALLBACK_INFO;
    ClassBuilder::new(ci)
        .version(java_version::V1_8)
        .field(A::PRIVATE | A::FINAL, "id", STRING)
        .field(A::PRIVATE | A::FINAL, "cancellable", "Z")
        .field(A::PRIVATE, "cancelled", "Z")
        .method(A::PUBLIC, "<init>", "(Ljava/lang/String;Z)V", |c| {
            c.aload(0)
                .invokespecial("java/lang/Object", "<init>", "()V")
                .aload(0)
                .aload(1)
                .putfield(ci, "id", STRING)
                .aload(0)
                .iload(2)
                .putfield(ci, "cancellable", "Z")
                .return_();
        })
        .method(A::PUBLIC, "getId", "()Ljava/lang/String;", |c| {
            c.aload(0).getfield(ci, "id", STRING).areturn();
        })
        .method(A::PUBLIC, "isCancellable", "()Z", |c| {
            c.aload(0).getfield(ci, "cancellable", "Z").ireturn();
        })
        .method(A::PUBLIC, "isCancelled", "()Z", |c| {
            c.aload(0).getfield(ci, "cancelled", "Z").ireturn();
        })
        .method(A::PUBLIC, "cancel", "()V", |c| {
            let ok = c.new_label();
            c.aload(0).getfield(ci, "cancellable", "Z").ifne(ok);
            c.new_("java/lang/IllegalStateException")
                .dup()
                .ldc("injection is not cancellable")
                .invokespecial(
                    "java/lang/IllegalStateException",
                    "<init>",
                    "(Ljava/lang/String;)V",
                )
                .athrow();
            c.place(ok)
                .aload(0)
                .iconst(1)
                .putfield(ci, "cancelled", "Z")
                .return_();
        })
        .to_bytes(&Hierarchy::new())
        .expect("CallbackInfo is valid")
}

fn callback_info_returnable() -> Vec<u8> {
    let cir = CALLBACK_INFO_RETURNABLE;
    ClassBuilder::new(cir)
        .version(java_version::V1_8)
        .super_class(CALLBACK_INFO)
        .field(A::PRIVATE, "returnValue", OBJECT)
        .method(A::PUBLIC, "<init>", "(Ljava/lang/String;Z)V", |c| {
            c.aload(0)
                .aload(1)
                .iload(2)
                .invokespecial(CALLBACK_INFO, "<init>", "(Ljava/lang/String;Z)V")
                .return_();
        })
        .method(
            A::PUBLIC,
            "<init>",
            "(Ljava/lang/String;ZLjava/lang/Object;)V",
            |c| {
                c.aload(0)
                    .aload(1)
                    .iload(2)
                    .invokespecial(CALLBACK_INFO, "<init>", "(Ljava/lang/String;Z)V")
                    .aload(0)
                    .aload(3)
                    .putfield(cir, "returnValue", OBJECT)
                    .return_();
            },
        )
        .method(A::PUBLIC, "getReturnValue", "()Ljava/lang/Object;", |c| {
            c.aload(0).getfield(cir, "returnValue", OBJECT).areturn();
        })
        .method(A::PUBLIC, "setReturnValue", "(Ljava/lang/Object;)V", |c| {
            c.aload(0)
                .invokevirtual(cir, "cancel", "()V")
                .aload(0)
                .aload(1)
                .putfield(cir, "returnValue", OBJECT)
                .return_();
        })
        .to_bytes(&Hierarchy::new())
        .expect("CallbackInfoReturnable is valid")
}

fn operation() -> Vec<u8> {
    const MH: &str = "Ljava/lang/invoke/MethodHandle;";
    let op = OPERATION;
    ClassBuilder::new(op)
        .version(java_version::V1_8)
        .access(A::PUBLIC | A::FINAL | A::SUPER)
        .field(A::PRIVATE | A::FINAL, "handle", MH)
        .field(A::PRIVATE | A::FINAL, "last", OBJECTS)
        .method(
            A::PRIVATE,
            "<init>",
            "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)V",
            |c| {
                c.aload(0)
                    .invokespecial("java/lang/Object", "<init>", "()V")
                    .aload(0)
                    // The operands are passed as they are, also to a method
                    // with variable arity.
                    .aload(1)
                    .invokevirtual(
                        "java/lang/invoke/MethodHandle",
                        "asFixedArity",
                        "()Ljava/lang/invoke/MethodHandle;",
                    )
                    .putfield(op, "handle", MH)
                    .aload(0)
                    .aload(2)
                    .putfield(op, "last", OBJECTS)
                    .return_();
            },
        )
        .method(
            A::PUBLIC | A::STATIC,
            "of",
            "(Ljava/lang/invoke/MethodHandle;)Lpatchit/runtime/Operation;",
            |c| {
                c.new_(op)
                    .dup()
                    .aload(0)
                    .iconst(0)
                    .anewarray("java/lang/Object")
                    .invokespecial(
                        op,
                        "<init>",
                        "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)V",
                    )
                    .areturn();
            },
        )
        .method(
            A::PUBLIC | A::STATIC,
            "bind",
            "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)Lpatchit/runtime/Operation;",
            |c| {
                c.new_(op)
                    .dup()
                    .aload(0)
                    .aload(1)
                    .invokespecial(
                        op,
                        "<init>",
                        "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)V",
                    )
                    .areturn();
            },
        )
        // Object[] all = {lookup, origName, origType, args...};
        // CallSite site = (CallSite) bootstrap.invokeWithArguments(all);
        // return new ConstantCallSite(constant(Operation.class, of(site.dynamicInvoker())));
        .method(
            A::PUBLIC | A::STATIC | A::VARARGS,
            "bootstrap",
            OPERATION_BOOTSTRAP,
            |c| {
                c.aload(6).arraylength().iconst(3).iadd();
                c.anewarray("java/lang/Object").astore(7);
                for (i, var) in [0, 4, 5].into_iter().enumerate() {
                    c.aload(7).iconst(i as i32).aload(var).aastore();
                }
                c.aload(6)
                    .iconst(0)
                    .aload(7)
                    .iconst(3)
                    .aload(6)
                    .arraylength()
                    .invokestatic(
                        "java/lang/System",
                        "arraycopy",
                        "(Ljava/lang/Object;ILjava/lang/Object;II)V",
                    )
                    .new_("java/lang/invoke/ConstantCallSite")
                    .dup()
                    .ldc(Constant::Class(op.into()))
                    .aload(3)
                    .aload(7)
                    .invokevirtual(
                        "java/lang/invoke/MethodHandle",
                        "invokeWithArguments",
                        "([Ljava/lang/Object;)Ljava/lang/Object;",
                    )
                    .checkcast("java/lang/invoke/CallSite")
                    .invokevirtual(
                        "java/lang/invoke/CallSite",
                        "dynamicInvoker",
                        "()Ljava/lang/invoke/MethodHandle;",
                    )
                    .invokestatic(
                        op,
                        "of",
                        "(Ljava/lang/invoke/MethodHandle;)Lpatchit/runtime/Operation;",
                    )
                    .invokestatic(
                        "java/lang/invoke/MethodHandles",
                        "constant",
                        "(Ljava/lang/Class;Ljava/lang/Object;)Ljava/lang/invoke/MethodHandle;",
                    )
                    .invokespecial(
                        "java/lang/invoke/ConstantCallSite",
                        "<init>",
                        "(Ljava/lang/invoke/MethodHandle;)V",
                    )
                    .areturn();
            },
        )
        .method(
            A::PUBLIC,
            "getHandle",
            "()Ljava/lang/invoke/MethodHandle;",
            |c| {
                // MethodHandles.insertArguments(handle,
                //     handle.type().parameterCount() - last.length, last)
                c.aload(0)
                    .getfield(op, "handle", MH)
                    .dup()
                    .invokevirtual(
                        "java/lang/invoke/MethodHandle",
                        "type",
                        "()Ljava/lang/invoke/MethodType;",
                    )
                    .invokevirtual("java/lang/invoke/MethodType", "parameterCount", "()I")
                    .aload(0)
                    .getfield(op, "last", OBJECTS)
                    .arraylength()
                    .isub()
                    .aload(0)
                    .getfield(op, "last", OBJECTS)
                    .invokestatic(
                        "java/lang/invoke/MethodHandles",
                        "insertArguments",
                        "(Ljava/lang/invoke/MethodHandle;I[Ljava/lang/Object;)\
                         Ljava/lang/invoke/MethodHandle;",
                    )
                    .areturn();
            },
        )
        // Object[] all = operands;
        // if (last.length != 0) {
        //     all = Arrays.copyOf(operands, operands.length + last.length, Object[].class);
        //     System.arraycopy(last, 0, all, operands.length, last.length);
        // }
        // return handle.invokeWithArguments(all);
        .method(
            A::PUBLIC | A::VARARGS,
            "call",
            "([Ljava/lang/Object;)Ljava/lang/Object;",
            |c| {
                let invoke = c.new_label();
                c.aload(1).astore(2);
                c.aload(0).getfield(op, "last", OBJECTS).arraylength();
                c.ifeq(invoke)
                    .aload(1)
                    .aload(1)
                    .arraylength()
                    .aload(0)
                    .getfield(op, "last", OBJECTS)
                    .arraylength()
                    .iadd()
                    .ldc(Constant::Class(OBJECTS.into()))
                    .invokestatic(
                        "java/util/Arrays",
                        "copyOf",
                        "([Ljava/lang/Object;ILjava/lang/Class;)[Ljava/lang/Object;",
                    )
                    .astore(2)
                    .aload(0)
                    .getfield(op, "last", OBJECTS)
                    .iconst(0)
                    .aload(2)
                    .aload(1)
                    .arraylength()
                    .aload(0)
                    .getfield(op, "last", OBJECTS)
                    .arraylength()
                    .invokestatic(
                        "java/lang/System",
                        "arraycopy",
                        "(Ljava/lang/Object;ILjava/lang/Object;II)V",
                    )
                    .place(invoke)
                    .aload(0)
                    .getfield(op, "handle", MH)
                    .aload(2)
                    .invokevirtual(
                        "java/lang/invoke/MethodHandle",
                        "invokeWithArguments",
                        "([Ljava/lang/Object;)Ljava/lang/Object;",
                    )
                    .areturn();
            },
        )
        .to_bytes(&Hierarchy::new())
        .expect("Operation is valid")
}

/// Boxing and unboxing of values of a field type, for passing them as
/// `Object`.
pub(crate) mod boxing {
    use patchit_classfile::{CodeBuilder, Insn, JStr, Opcode};

    /// `(wrapper, valueOf descriptor, unboxing method, its descriptor)`.
    fn wrapper(desc: &str) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
        Some(match desc {
            "Z" => (
                "java/lang/Boolean",
                "(Z)Ljava/lang/Boolean;",
                "booleanValue",
                "()Z",
            ),
            "B" => ("java/lang/Byte", "(B)Ljava/lang/Byte;", "byteValue", "()B"),
            "C" => (
                "java/lang/Character",
                "(C)Ljava/lang/Character;",
                "charValue",
                "()C",
            ),
            "S" => (
                "java/lang/Short",
                "(S)Ljava/lang/Short;",
                "shortValue",
                "()S",
            ),
            "I" => (
                "java/lang/Integer",
                "(I)Ljava/lang/Integer;",
                "intValue",
                "()I",
            ),
            "J" => ("java/lang/Long", "(J)Ljava/lang/Long;", "longValue", "()J"),
            "F" => (
                "java/lang/Float",
                "(F)Ljava/lang/Float;",
                "floatValue",
                "()F",
            ),
            "D" => (
                "java/lang/Double",
                "(D)Ljava/lang/Double;",
                "doubleValue",
                "()D",
            ),
            _ => return None,
        })
    }

    /// Value of type `desc` on the stack -> an `Object`.
    pub fn box_value(b: &mut CodeBuilder<'_, '_>, desc: &str) {
        if let Some((w, value_of, _, _)) = wrapper(desc) {
            b.invokestatic(w, "valueOf", value_of);
        }
    }

    /// An `Object` on the stack -> a value of type `desc`.
    pub fn unbox_value(b: &mut CodeBuilder<'_, '_>, desc: &str) {
        if let Some((w, _, m, mdesc)) = wrapper(desc) {
            b.checkcast(w).invokevirtual(w, m, mdesc);
        } else if desc != "Ljava/lang/Object;" {
            let ty = desc
                .strip_prefix('L')
                .and_then(|d| d.strip_suffix(';'))
                .unwrap_or(desc);
            b.emit(Insn::Type(Opcode::Checkcast, JStr::from(ty.to_owned())));
        }
    }
}
