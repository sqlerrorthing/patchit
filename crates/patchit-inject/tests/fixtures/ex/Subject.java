package ex;

class Base {
    final String baseName;

    Base(String name) {
        baseName = name;
    }
}

public class Subject extends Base {
    String log = "";

    public Subject(int x) {
        super(new StringBuilder("b").append(x).toString());
        log += "ctor;";
    }

    public int score(int a) {
        int bonus = a * 2;
        return bonus + 1;
    }

    public String title() {
        return "Title";
    }

    public double area(double r) {
        return r * r * 3.0;
    }

    public String join(String a, int n, String b) {
        return a + n + b;
    }

    public String callJoin() {
        return join("x", 5, "y");
    }

    public long legacy(long v) {
        return v + 1;
    }

    public void hello() {
        System.out.println("hello");
    }

    public int param(int p) {
        return p;
    }
}
