package com.llamalad7.mixinextras.injector.wrapoperation;

/** Stands for the class of MixinExtras in the tests. */
@FunctionalInterface
public interface Operation<R> {
    R call(Object... args);
}
