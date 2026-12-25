package com.llamalad7.mixinextras.sugar.impl.ref.generated;

/** Stands for a class MixinExtras generates. */
public class LocalIntRefImpl implements com.llamalad7.mixinextras.sugar.ref.LocalIntRef {
    private int value;

    public void init(int value) {
        this.value = value;
    }

    public int dispose() {
        return value;
    }

    public int get() {
        return value;
    }

    public void set(int value) {
        this.value = value;
    }
}
