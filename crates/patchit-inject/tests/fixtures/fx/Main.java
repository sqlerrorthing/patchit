package fx;

public class Main {
    public static void main(String[] args) {
        Target t = new Target();
        System.out.println("hp " + t.readHp());
        System.out.println("raw " + t.rawHp());
        System.out.println("damage " + t.damage(5));
        t.tick("a");
        t.tick("skip");
        t.tick("b");
        System.out.println("compute " + t.compute(3));
        System.out.println("greet " + Target.greet("w"));
        System.out.println("sign " + t.sign(5) + " " + t.sign(-5) + " " + t.sign(0));
        System.out.println("loop " + t.loop(4));
    }
}
