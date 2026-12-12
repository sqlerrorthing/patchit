package ex;

import patchit.runtime.CallbackInfo;
import patchit.runtime.CallbackInfoReturnable;

public class Hooks {
    public static void ctorHead(Subject s, int x) {
        System.out.println("ctor_head base=" + s.baseName + " x=" + x);
    }

    public static void scoreHead(Subject s, int a, CallbackInfoReturnable cir) {
        if (a < 0) {
            cir.setReturnValue(777);
        }
    }

    public static int bonus(int v) {
        return v + 1000;
    }

    public static String titleConst(String s) {
        return s + "!";
    }

    public static void titleReturn(Subject s, CallbackInfoReturnable cir) {
        cir.setReturnValue(cir.getReturnValue() + "?");
    }

    public static double pi(double c) {
        return 4.0;
    }

    public static int times10(int n) {
        return n * 10;
    }

    public static String lastArg(String a, int n, String b) {
        return b + "|" + n;
    }

    public static long legacy(Subject s, long v) {
        return v * 100;
    }

    public static void hello(Subject s, CallbackInfo ci) {
        System.out.println("hook hello " + ci.getId());
        ci.cancel();
    }

    public static int param(int p) {
        return p + 1;
    }
}
