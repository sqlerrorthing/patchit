package t;

import java.lang.reflect.InvocationTargetException;
import java.util.Arrays;

/** Runs {@code run()} of every case and prints {@code Name = result}. */
public class Main {
    static final String[] CASES = {
        "MultiA", "MultiB", "NotSub", "Shared", "CtorHead", "CtorBody", "CovariantReturn",
        "CovariantCount", "BridgeOnly", "Generated", "Arrays_",
        "Vars", "Args", "Locals", "LocalWrong", "Debug",
    };

    public static void main(String[] args) throws Exception {
        if (args.length > 0) {
            for (String c : CASES) Class.forName("t." + c);
            System.out.println("READY " + ProcessHandle.current().pid());
            System.in.read();
        }
        for (String c : CASES) {
            Object r;
            try {
                var m = Class.forName("t." + c).getDeclaredMethod("run");
                m.setAccessible(true);
                r = m.invoke(null);
            } catch (InvocationTargetException e) {
                r = e.getCause();
            } catch (LinkageError e) {
                r = e.getClass().getName();
            }
            System.out.println(c + " = " + r);
        }
    }
}

class Base { int k = 5; }

class MultiA extends Base {
    int m() { return 1; }
    static String run() { return "" + new MultiA().m(); }
}

class MultiB extends Base {
    int m() { return 2; }
    static String run() { return "" + new MultiB().m(); }
}

/** Not a {@code Base}, though a mixin with {@code view = Base} targets it. */
class NotSub {
    int m() { return 1; }
    static String run() { return "" + new NotSub().m(); }
}

/** Targeted by a good mixin and by three broken ones. */
class Shared {
    static int a() { return 1; }
    static int b() { return 1; }
    static String run() { return a() + "," + b(); }
}

/** A handler that takes the instance before {@code super(..)}. */
class CtorHead {
    final int v;
    CtorHead(int x) { this.v = x; }
    static String run() { return "" + new CtorHead(1).v; }
}

class CtorBody {
    int v;
    CtorBody(int x) { v += x; }
    static String run() { return "" + new CtorBody(1).v; }
}

class Getter { Object get() { return "base"; } }

class CovariantReturn extends Getter {
    @Override String get() { return "real"; }
    static String run() { Getter g = new CovariantReturn(); return "" + g.get(); }
}

class CovariantCount extends Getter {
    static int calls;
    @Override String get() { return "real"; }
    static String run() { Getter g = new CovariantCount(); g.get(); return "" + calls; }
}

/** The descriptor in {@code method = ".."} names the bridge. */
class BridgeOnly extends Getter {
    static int calls;
    @Override String get() { return "real"; }
    static String run() {
        BridgeOnly b = new BridgeOnly();
        b.get();
        ((Getter) b).get();
        return "" + calls;
    }
}

class Generated {
    int m(int x) { return x; }
    static String run() { return "" + new Generated().m(1); }
}

/** Compiled without variable names, like all of this file. */
class Vars {
    static int head(int a, int b) { return a * 10 + b; }
    static int store(int a) { int x = a + 1; long y = 2; x = x * 2; return x + (int) y; }
    static int load(int a) { int x = a; return x + x; }
    static String ref(String s, int n) { String t = s + n; return t; }
    static int wrong(int a) { long y = 1; return a + (int) y; }
    static String run() {
        return head(1, 2) + " " + store(1) + " " + load(1) + " " + ref("a", 1) + " " + wrong(1);
    }
}

class Args {
    final String s;
    Args(int a, String b, double c) { s = a + b + c; }
    int add(int a, long b, byte c) { return a + (int) b * 10 + c * 100; }
    int call(int k) { return add(1, 2L, (byte) 3) + k; }
    static String make() { return new Args(1, "x", 2.5).s; }
    static int one(int[] a) { return a.length; }
    static int callOne() { return one(new int[1]); }
    static int two(int a, int b) { return a + b; }
    static int callTwo() { return two(1, 2); }
    static String run() {
        return new Args(0, "", 0).call(5) + " " + make() + " " + callOne() + " " + callTwo();
    }
}

class Locals {
    static String log = "";
    int f = 3;
    static int g(int x) { return x; }
    int m(int a, String s) {
        double d = a / 2.0;
        int i = a * 2;
        if (i > 100) return -1;
        Object o = s;
        int r = g(i) + 1;
        return r;
    }
    /** {@code v} is in another slot at each call. */
    static int slots(boolean b) {
        if (b) { String v = "one"; return g(1); }
        else { long pad = 0; String v = "two"; return g(2) + (int) pad; }
    }
    static String run() {
        String r = new Locals().m(4, "s") + " " + slots(true) + slots(false);
        return r + " " + log;
    }
}

class LocalWrong {
    static int m(int a) { long x = 5; return a + (int) x; }
    static String run() { return "" + m(1); }
}

class Arrays_ {
    static int sum(int[] a, String[] names) { return a.length; }
    static int[] make(int n) { return new int[n]; }
    static String join(String[] a) { return String.join("-", a); }
    static String callJoin() { return join(new String[] {"a", "b"}); }
    static int[][] grid() { return new int[][] {{1}, {2, 3}}; }
    static byte[] early() { return new byte[] {1}; }

    static String run() {
        return sum(new int[] {1, 2, 3}, new String[] {"x", "yy"})
            + " " + Arrays.toString(make(2))
            + " " + callJoin()
            + " " + Arrays.deepToString(grid())
            + " " + Arrays.toString(early());
    }
}
