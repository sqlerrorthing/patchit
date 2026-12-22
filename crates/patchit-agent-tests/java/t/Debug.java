package t;

/** Compiled with variable names ({@code javac -g}). */
class Debug {
    static int m(int a) {
        int first = a + 1;
        int second = first * 2;
        Object[] items = new String[] {"q"};
        return first + second + items.length;
    }

    static String run() { return "" + m(1); }
}
