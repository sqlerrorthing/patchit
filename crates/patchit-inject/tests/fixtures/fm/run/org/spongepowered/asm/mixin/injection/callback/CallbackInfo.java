package org.spongepowered.asm.mixin.injection.callback;

/** Stands for the class of Mixin in the tests. */
public class CallbackInfo {
    private final boolean cancellable;
    private boolean cancelled;

    public CallbackInfo(String name, boolean cancellable) {
        this.cancellable = cancellable;
    }

    public final boolean isCancelled() {
        return cancelled;
    }

    public void cancel() {
        if (!cancellable) throw new IllegalStateException("not cancellable");
        cancelled = true;
    }
}
