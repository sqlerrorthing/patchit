package fm;

public class Main {
    static String tick(int n) {
        Shop s = new Shop();
        s.tick(n);
        return s.log.toString();
    }

    static String early(int n) {
        Hooks.exits = 0;
        return new Shop().early(n) + " in " + Hooks.exits;
    }

    static int written(int v) {
        Shop s = new Shop();
        s.writeField(v);
        return s.hp;
    }

    public static void main(String[] args) {
        Shop s = new Shop();
        System.out.println("tick 1 " + tick(1));
        System.out.println("tick -1 " + tick(-1));
        System.out.println("tick 7 " + tick(7));
        for (int n : new int[] {1, 2, 3, 7, 8}) {
            System.out.println("early " + n + " " + early(n));
        }
        System.out.println("constants " + s.constants(3) + " " + s.constants(7));
        if (args.length > 0) return;
        System.out.println("redirected " + s.redirected(3));
        System.out.println("wrapped " + s.wrapped(3));
        System.out.println("both " + s.both(3));
        System.out.println("twice " + s.twice(3));
        System.out.println("readField " + s.readField());
        System.out.println("writeField " + written(3));
        System.out.println("statics " + s.statics(3));
        System.out.println("made " + s.made("a") + " " + s.madeWrapped("a"));
        System.out.println("overwritten " + s.overwritten(3));
        System.out.println("wrappedMethod " + s.wrappedMethod(3));
        System.out.println("locals " + s.locals(3));
        System.out.println("conditional " + new Shop().conditional(3) + " " + new Shop().conditional(10));
        System.out.println("isText " + s.isText("a") + " " + s.isText(1) + " " + s.isText(null));
        System.out.println("cancellable " + s.cancellable(3) + " " + s.cancellable(7));
    }
}
