import java.util.*;
import java.util.function.*;

/** Exercises many bytecode shapes produced by javac. */
public class Fixture {
    enum Color { RED, GREEN, BLUE }

    record Point(int x, int y) {
        Point {
            if (x < 0) throw new IllegalArgumentException("x");
        }
    }

    sealed interface Shape permits Circle, Square {}
    record Circle(double r) implements Shape {}
    record Square(double side) implements Shape {}

    static long counter = 1L << 40;
    static final double D = 2.5;
    private final Object lock = new Object();
    private int field;

    static int compute(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            if (i % 3 == 0) continue;
            sum += i * 31 ^ (sum >>> 3);
        }
        return sum;
    }

    static String table(int k) {
        switch (k) {
            case 0: return "zero";
            case 1: return "one";
            case 2: return "two";
            case 3: return "three";
            default: return "many";
        }
    }

    static int lookup(String s) {
        return switch (s) {
            case "alpha" -> 1;
            case "beta" -> 2;
            case "gamma" -> 3;
            default -> -1;
        };
    }

    static double area(Shape s) {
        return switch (s) {
            case Circle c -> Math.PI * c.r() * c.r();
            case Square q -> q.side() * q.side();
        };
    }

    static String tryCatch(int[] a, int i) {
        StringBuilder sb = new StringBuilder();
        try {
            sb.append(a[i]);
        } catch (ArrayIndexOutOfBoundsException | NullPointerException e) {
            sb.append("caught ").append(e.getClass().getSimpleName());
        } finally {
            sb.append(";finally");
        }
        return sb.toString();
    }

    int sync(int d) {
        synchronized (lock) {
            field += d;
            return field;
        }
    }

    static long longs(long a, double b, float c) {
        long r = a;
        for (double x = b; x < 100.0; x *= 1.5f + c) {
            r = r * 7 + (long) x;
            if (r > Integer.MAX_VALUE) r -= Integer.MAX_VALUE;
        }
        return r + counter;
    }

    static int[][][] arrays() {
        int[][][] m = new int[2][3][4];
        m[1][2][3] = 7;
        Object[] objs = new String[] {"a", "b"};
        return objs.length == 2 ? m : null;
    }

    static <T extends Comparable<T>> T max(List<T> list) {
        T best = null;
        for (T t : list) {
            if (best == null || t.compareTo(best) > 0) best = t;
        }
        return best;
    }

    class Inner {
        int get() { return field * 2; }
    }

    public static void main(String[] args) {
        System.out.println(compute(100));
        for (int i = -1; i < 5; i++) System.out.println(table(i));
        System.out.println(lookup("beta") + lookup("delta"));
        System.out.printf("%.3f %.3f%n", area(new Circle(1)), area(new Square(2)));
        System.out.println(tryCatch(new int[] {1, 2}, 1));
        System.out.println(tryCatch(new int[] {1, 2}, 5));
        System.out.println(tryCatch(null, 0));
        Fixture f = new Fixture();
        System.out.println(f.sync(5) + f.sync(6));
        System.out.println(f.new Inner().get());
        System.out.println(longs(3L, 1.5, 0.25f));
        System.out.println(arrays()[1][2][3]);
        System.out.println(max(Arrays.asList("pear", "apple", "zoo", "kiwi")));
        Function<Integer, String> fn = x -> "v" + x + D;
        Supplier<List<Color>> sup = () -> List.of(Color.values());
        System.out.println(fn.apply(42) + " " + sup.get() + " " + new Point(3, 4));
        try {
            new Point(-1, 0);
        } catch (IllegalArgumentException e) {
            System.out.println("bad point " + e.getMessage());
        }
        char c = 'Ж';
        String s = "nul\0char and emoji 😀 " + c;
        System.out.println(s.length() + " " + s.codePointCount(0, s.length()));
    }
}
