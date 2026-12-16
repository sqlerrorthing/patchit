package mx;

public class Hooks {
    public static final Cart ALT = new Cart("alt");

    public static int plusOne(int v) {
        return v + 1;
    }

    public static int twice(int v, Cart self) {
        return v * 2;
    }

    public static int countRead(int c) {
        return c + 100;
    }

    public static int seven(int v) {
        return v * 10;
    }

    public static Box box(Box b) {
        b.v = b.v + "!";
        return b;
    }

    public static boolean allowNote(Cart recv, String s) {
        return !s.equals("skip");
    }

    public static boolean allowNote2(Cart recv, String s, String arg, Cart self) {
        return !arg.equals("no");
    }

    public static boolean allowCount(Cart recv, int v) {
        return v < 5;
    }

    public static Cart recvLabel(Cart c, String suffix) {
        return ALT;
    }

    public static Cart recvName(Cart c, Cart self) {
        return self;
    }

    public static void assigned(Cart self) {
        self.log.append("hook;");
    }

    public static int sliced(int v) {
        return v + 1000;
    }
}
