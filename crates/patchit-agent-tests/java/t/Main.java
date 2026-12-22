package t;

import java.lang.reflect.InvocationTargetException;
import java.util.Arrays;

/** Runs {@code run()} of every case and prints {@code Name = result}. */
public class Main {
    static final String[] CASES = {
        "MultiA", "MultiB", "NotSub", "Shared", "CtorHead", "CtorBody", "CovariantReturn",
        "CovariantCount", "BridgeOnly", "Generated", "Arrays_",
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
