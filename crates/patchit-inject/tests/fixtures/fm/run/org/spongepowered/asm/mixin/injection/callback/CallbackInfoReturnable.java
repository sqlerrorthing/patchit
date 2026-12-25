package org.spongepowered.asm.mixin.injection.callback;

/** Stands for the class of Mixin in the tests. */
public class CallbackInfoReturnable<R> extends CallbackInfo {
    private Object value;

    public CallbackInfoReturnable(String name, boolean cancellable) {
        super(name, cancellable);
    }

    public CallbackInfoReturnable(String name, boolean cancellable, int value) {
        super(name, cancellable);
        this.value = value;
    }

    public void setReturnValue(R value) {
        cancel();
        this.value = value;
    }

    @SuppressWarnings("unchecked")
    public R getReturnValue() {
        return (R) value;
    }

    public int getReturnValueI() {
        return (Integer) value;
    }
}
