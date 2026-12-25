package com.llamalad7.mixinextras.injector.wrapoperation;

/** Stands for the class of MixinExtras in the tests. */
public class WrapOperationRuntime {
    public static void checkArgumentCount(Object[] args, int count, String types) {
        if (args.length != count) throw new IllegalArgumentException(types);
    }
}
