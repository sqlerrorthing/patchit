package t;

/** Compiled for Java 8, where {@code a + b} is a {@code StringBuilder}. */
class Old {
    static Object obj = Integer.valueOf(7);
    static String concat(int hp, long max) { return "hp " + hp + '/' + max + "!"; }
    static String types(byte b, char c, boolean z, float f, double d, Object o, String s) {
        return "" + b + c + z + f + d + o + s + null + 1.5f;
    }
    static String branch(int a, String s) { return "<" + (a > 1 ? s : "one") + (a > 1 || s == null) + ">"; }
    static String nested(int a) { return "(" + a + id("[" + a + "]") + ")"; }
    static String id(String s) { return s; }
    static String redirected(int a) { return a + "x"; }
    static String second(int a) { String s = "a" + a; s += a; return s + "z"; }
    static String all(int a) { return "a" + a; }
    static String twice(int a) { return "t" + a; }
    static String shared(int a, int b) { return "s" + a + b; }
    /** Not a concatenation. */
    static String byHand(int a) {
        StringBuilder sb = new StringBuilder();
        sb.append(a).append("h");
        return sb.toString() + a;
    }
    static String loop() {
        String all = "";
        for (int i = 0; i < 3; i++) all = concat(i, 9) + ";" + all;
        return all.replace(' ', '_');
    }
    static String run() {
        return loop() + " " + types((byte) 1, 'c', true, 0.5f, 2.5, obj, "s") + " " + branch(1, "s")
            + branch(2, "s") + " " + nested(1) + " " + redirected(1) + " " + second(1) + " " + all(1)
            + " " + twice(1) + " " + shared(1, 2) + " " + byHand(1);
    }
}

/** An interface gets no methods. */
interface OldInterface {
    static String concat(int a) { return "i" + a; }
}
