package wo;

import java.util.List;

public class Shop {
    private int stock = 3;
    private static int sold = 0;

    private int price(int qty) {
        return qty * 10;
    }

    static String tag(String s) {
        return "[" + s + "]";
    }

    /** Wrapped: private instance call. */
    public int total(int qty) {
        return price(qty) + 1;
    }

    /** Wrapped: static call; the hook calls it twice. */
    public String label(String s) {
        return tag(s);
    }

    /** Wrapped: interface call; the hook may skip it. */
    public int size(List<String> l) {
        return l.size();
    }

    /** Wrapped: private field read and write, static field write. */
    public int sell() {
        stock = stock - 1;
        sold = sold + 1;
        return stock;
    }

    public static int sold() {
        return sold;
    }

    /** Wrapped: void call. */
    public void log(StringBuilder sb) {
        note(sb);
    }

    private void note(StringBuilder sb) {
        sb.append("x");
    }
}
