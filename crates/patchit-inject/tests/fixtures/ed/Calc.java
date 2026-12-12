package ed;

import java.util.ArrayList;
import java.util.List;

public class Calc {
    private int base;

    public Calc(int base) {
        this.base = base;
    }

    public int score(int x) {
        int r = Math.abs(x) + base;
        if (r > 100) {
            return 100;
        }
        return r;
    }

    public static String greet(String who) {
        return "Hello, " + who;
    }

    public static List<String> names() {
        List<String> l = new ArrayList<>();
        l.add("a");
        l.add("b");
        return l;
    }

    public static void main(String[] args) {
        Calc c = new Calc(1);
        System.out.println(c.score(-5));
        System.out.println(c.score(42));
        System.out.println(c.score(500));
        System.out.println(greet("world"));
        System.out.println(names());
    }
}
