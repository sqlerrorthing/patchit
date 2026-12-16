package mx;

public class Main {
    public static void main(String[] args) {
        Cart c = new Cart("main");
        System.out.println("price " + c.price(3));
        System.out.println("boxes " + c.boxes());
        c.record("a");
        c.record("skip");
        c.record("no");
        System.out.println("record " + c.log + " " + c.count);
        System.out.println("describe " + c.describe(new Cart("arg")));
        Cart d = new Cart("d");
        System.out.println("assign " + d.assign() + " " + d.log);
        System.out.println("sliced " + c.sliced());
    }
}
