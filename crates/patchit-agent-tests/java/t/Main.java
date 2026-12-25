package t;

import java.lang.reflect.InvocationTargetException;
import java.util.Arrays;

/** Runs {@code run()} of every case and prints {@code Name = result}. */
public class Main {
    static final String[] CASES = {
        "MultiA", "MultiB", "NotSub", "Shared", "CtorHead", "CtorBody", "CovariantReturn",
        "CovariantCount", "BridgeOnly", "Generated", "Arrays_",
        "Vars", "Args", "Locals", "LocalWrong", "Debug", "Creates", "CtorCall",
        "Dynamic", "Old", "OldInterface_", "Wraps", "Names", "Early", "Loose", "Overloads", "Mutable", "Elements", "Statics", "StaticsNoInit", "Loaders", "Mixed", "Report",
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

class Made {
    final String s;
    Made(int a, String b) { s = b + a; }
    Made(String s) { this.s = s; }
    static String text(Made m) { return m == null ? "null" : m.s; }
}

/** Creation of objects. */
class Creates {
    static String redirected(int x) { return new Made(x, "a").s; }
    /** One object made for the other's arguments, with a branch in them. */
    String nested(int x) {
        try {
            return new Made(x, new Made(x > 0 ? 1 : 2, "in").s).s;
        } catch (IllegalStateException e) {
            return e.getMessage();
        }
    }
    static String byCall() { return new Made("one").s + new Made(2, "two").s; }
    static String replaced() { return Made.text(new Made("x")); }
    static String both() { return new Made(1, "b").s; }
    static String thrown() {
        try {
            return new String(new char[1], 5, 5);
        } catch (IndexOutOfBoundsException e) {
            return "caught";
        }
    }
    static String run() {
        return redirected(1) + " " + new Creates().nested(3) + " " + byCall() + " " + replaced()
            + " " + both() + " " + thrown();
    }
}

/** A {@code super(..)} call cannot be redirected. */
class CtorCall extends Made {
    CtorCall() { super("super"); }
    static String run() { return new CtorCall().s; }
}

/** {@code invokedynamic}: string concatenation, lambdas, method references. */
class Dynamic {
    String log = "";
    static String concat(int hp, long max) { return "hp " + hp + "/" + max; }
    static String arg(int a, String b) { return a + b; }
    static String args(int a, String b) { return a + "," + b; }
    static String redirected(char c) { return c + "!"; }
    static String second(int a) { String s = "a" + a; return s + a; }
    void lambda(int k) { Runnable r = () -> log += "<" + k + ">"; r.run(); r.run(); }
    static String ref(String s) {
        java.util.function.Supplier<String> t = s::trim, u = s::toUpperCase;
        return t.get() + u.get();
    }
    static String loop() {
        String all = "";
        for (int i = 0; i < 3; i++) all = concat(i, 9) + ";" + all;
        return all.replace(' ', '_');
    }
    static String run() {
        Dynamic d = new Dynamic();
        d.lambda(1);
        return loop() + " " + arg(1, "b") + " " + args(1, "b") + " " + redirected('c') + " "
            + second(1) + " " + d.log + " " + ref(" r ");
    }
}

class OldInterface_ {
    static String run() { return OldInterface.concat(1); }
}

/** Operations that several mixins wrap. */
class Wraps {
    int base = 100;
    String name = "n";
    static int twice(int a) { return a * 2; }
    private long half(long a, int b) { return a / 2 + b; }
    static int call(int a) { return twice(a); }
    long instance(long a) { return half(a, 1); }
    String field() { return name; }
    static Object create(String s) { return new StringBuilder(s).append("."); }
    static String concat(int a) { return "c" + a; }
    static int redirected(int a) { return twice(a) + 1; }
    static int locals(int a) { int b = a + 1; String s = "s"; int r = twice(a); return r + b * 100 + s.length() * 10000; }
    static String varargs(int a) { return String.format("%s-%s", a, "x"); }
    static int array(int[] a) { return a[1]; }
    static int cloned(int[] a) { int[] b = a.clone(); b[0] = 9; return a[0] * 10 + b[0]; }
    static int around(int a) { return twice(a); }
    static void none() { nothing(1); }
    static int seen;
    static void nothing(int a) { seen += a; }
    static String run() {
        Wraps w = new Wraps();
        none();
        return call(1) + " " + w.instance(10) + " " + w.field() + " " + create("a") + " " + concat(1)
            + " " + redirected(1) + " " + locals(1) + " " + varargs(1) + " " + array(new int[] {1, 2})
            + " " + around(1) + " " + seen + " " + cloned(new int[] {1});
    }
}

/** Has a field with the name of a unique one, and so does a subclass. */
class Names {
    int n = 5;
    int count() { return n; }
    static String run() {
        Names a = new Names(), b = new NamesSub();
        return a.count() + " " + a.count() + " " + b.count() + " " + a.n + " " + ((NamesSub) b).n;
    }
}
class NamesSub extends Names { int n = 9; }

/** The inner class writes {@code this$0} before {@code super()}. */
class Early {
    int k = 4;
    class In { int get() { return k; } }
    static String run() { return "" + new Early().new In().get(); }
}

/** `Object` fits both `take`s. */
class Overloads {
    static String take(Integer a) { return "int"; }
    static String take(Thread a) { return "thread"; }
    static String run() { return take(1) + take((Thread) null); }
}

/** Types that the mixins have no bindings for. */
class Loose implements Comparable<Loose> {
    public int compareTo(Loose o) { return 1; }
    static class Item {
        final String name;
        Item(String name) { this.name = name; }
        int size() { return name.length(); }
        public String toString() { return "<" + name + ">"; }
    }
    static class Big extends Item {
        private final int name = 7;
        Big(String name) { super(name); }
        int size() { return super.size() * 100; }
        int number() { return name; }
    }
    static Item pick(Item a, Item[] all) { return a; }
    static Item pick(int a) { return new Item("int" + a); }
    static Item get() { return new Item("got"); }
    static Item wrapped(Item a) { return pick(a, new Item[] {new Item("other")}); }
    static Item wrong(Item a) { return pick(a, null); }
    static Item wrongInner(Item a) { return pick(a, null); }
    static String[][] names() { return new String[][] {{"x"}, {"y"}}; }
    static String parent(Big b) { return ""; }
    static String run() {
        Item a = new Item("a"), b = new Item("b");
        String s = pick(a, new Item[] {b}) + "" + pick(3) + get() + wrapped(a) + names()[0][0];
        try { s += " " + wrong(a).size(); } catch (ClassCastException e) { s += " refused"; }
        try { s += " " + wrongInner(a).size(); } catch (ClassCastException e) { s += " refused"; }
        s += " " + new Loose().compareTo(new Loose());
        return s + " " + parent(new Big("big"));
    }
}

/** Locals that handlers change. */
class Mutable {
    static int all(int a, String s, long l) {
        boolean z = a > 100;
        byte b = 1; char c = 'a'; short h = 2; float f = 1.5f; double d = 2.5;
        int[] arr = {1};
        Mutable.log(a);
        log += " " + z + b + c + h + f + d + arr.length + s + l;
        return a;
    }
    static String log = "";
    static void log(int x) { log += x; }
    static void fail() { throw new IllegalStateException(); }
    static int cancel(int a) { a += 1; return a; }
    static int loop(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) sum += twice(i);
        return sum;
    }
    static int twice(int x) { return x * 2; }
    static int thrown(int a) {
        try { twice(a); } catch (IllegalStateException e) { return a; }
        return -1;
    }
    static String run() {
        int r = all(1, "s", 5);
        return log + " " + r + " " + cancel(1) + " " + loop(10) + " " + thrown(3);
    }
}

/** Array elements. */
class Elements {
    int[] slots = {1, 2, 3};
    final int[] other = {7};
    static String[] names = {"a", "b"};
    long[][] grid = {{1, 2}, {3, 4}};
    boolean[] flags = {true, false};
    byte[] bytes = {5};
    int get(int i) { return other[0] * 100 + slots[i]; }
    int viaLocal(int i) { int[] s = slots; int[] o = other; return s[i] + o[0]; }
    void set(int i, int v) { slots[i] = v; }
    void add(int v) { for (int i = 0; i < slots.length; i++) slots[i] += v; }
    static String name(int i) { return names[i] + i; }
    long cell(int x, int y) { return grid[x][y]; }
    void setCell(int x, int y, long v) { grid[x][y] = v; }
    boolean flag(int i) { return flags[i]; }
    int byteAt(int i) { return bytes[i]; }
    int len() { return slots.length + other.length; }
    static String bounds(int i) {
        try { return names[i]; } catch (ArrayIndexOutOfBoundsException e) { return "caught"; }
    }
    static String run() {
        Elements e = new Elements();
        String r = e.get(1) + " " + e.viaLocal(1) + " ";
        e.set(0, 5);
        e.set(1, -5);
        r += Arrays.toString(e.slots) + " ";
        e.add(1);
        r += Arrays.toString(e.slots) + " " + name(1) + " " + e.cell(1, 0) + " ";
        e.setCell(0, 1, 9);
        return r + Arrays.deepToString(e.grid) + " " + e.flag(0) + e.byteAt(0) + " " + e.len()
            + " " + bounds(9);
    }
}

class Statics {
    static int base = 5;
    static int next() { return base; }
    static String run() { return next() + "," + next() + "," + new Statics().inst(); }
    int inst() { return 1; }
}

/** No static initializer of its own. */
class StaticsNoInit {
    static int next() { return 1; }
    static String run() { return next() + "," + next(); }
}

/** Defined by several class loaders; {@code id} tells the copies apart. */
class Twice {
    static int id;
    static Twice last;
    int hp;
    Twice(int hp) { this.hp = hp; }
    int m() { return 1; }
    Twice self() { return this; }
    int twice() { return hp * 2; }
    int count() { return 0; }
    Twice made(int hp) { return new Twice(hp); }
    static String run() {
        Twice t = new Twice(id * 10);
        return t.m() + ":" + (t.self() != t) + ":" + (last != null ? last.hp : -1)
            + ":" + t.made(3).hp + t.made(4).hp + ":" + t.count() + t.count();
    }
}

/** Two more copies of {@code Twice}, in loaders the context loader does not know. */
class Loaders {
    static class Own extends ClassLoader {
        Own() { super(Loaders.class.getClassLoader()); }
        @Override protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
            if (!name.equals("t.Twice")) return super.loadClass(name, resolve);
            Class<?> c = findLoadedClass(name);
            if (c != null) return c;
            try (var in = getResourceAsStream("t/Twice.class")) {
                byte[] b = in.readAllBytes();
                return defineClass(name, b, 0, b.length);
            } catch (java.io.IOException e) {
                throw new ClassNotFoundException(name, e);
            }
        }
    }
    static final Class<?>[] COPIES = new Class<?>[2];
    static {
        try {
            for (int i = 0; i < COPIES.length; i++) {
                COPIES[i] = new Own().loadClass("t.Twice");
                var id = COPIES[i].getDeclaredField("id");
                id.setAccessible(true);
                id.setInt(null, i + 1);
            }
        } catch (ReflectiveOperationException e) {
            throw new ExceptionInInitializerError(e);
        }
    }
    static String run() throws Exception {
        StringBuilder sb = new StringBuilder();
        for (Class<?> c : COPIES) {
            var m = c.getDeclaredMethod("run");
            m.setAccessible(true);
            try {
                sb.append(m.invoke(null)).append(' ');
            } catch (InvocationTargetException e) {
                sb.append(e.getCause()).append(' ');
            }
        }
        return sb.toString().trim();
    }
}

/** A target that nothing loads. */
class NeverLoaded { }

class Report {
    static String report() { return ""; }
    static String run() { return report(); }
}

/**
 * A class another tool changed before the JVM defined it, as mod loaders do
 * with the original Mixin: the loader's resource is still the original. Here
 * a "redirect" took the place of {@code price}, and one {@code price} was
 * inserted before.
 */
class Mixed {
    static final String GAME = "t.MixedGame";

    static String run() throws Exception {
        var loader = new ClassLoader(Mixed.class.getClassLoader()) {
            @Override
            protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
                if (!name.equals(GAME)) return super.loadClass(name, resolve);
                Class<?> c = findLoadedClass(name);
                if (c != null) return c;
                // The changed class is compiled as t.MixedGamf.
                try (var in = getResourceAsStream("t/MixedGamf.class")) {
                    byte[] b = in.readAllBytes();
                    String s = new String(b, "ISO-8859-1").replace("MixedGamf", "MixedGame");
                    b = s.getBytes("ISO-8859-1");
                    return defineClass(name, b, 0, b.length);
                } catch (java.io.IOException e) {
                    throw new ClassNotFoundException(name, e);
                }
            }
        };
        var m = loader.loadClass(GAME).getDeclaredMethod("total", int.class);
        m.setAccessible(true);
        return "" + m.invoke(null, 3);
    }
}

class MixedGame {
    static int price(int x) { return x * 2; }
    static int total(int x) { return price(x) * 1000 + price(x + 1); }
}

class MixedGamf {
    static int price(int x) { return x * 2; }
    static int redirect$price(int x) { return price(x) + 1; }
    static int total(int x) { price(50); return redirect$price(x) * 1000 + price(x + 1); }
}
