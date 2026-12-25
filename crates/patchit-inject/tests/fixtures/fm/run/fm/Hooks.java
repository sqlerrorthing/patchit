package fm;

import patchit.runtime.Operation;

/** The handlers of the patches applied after the mixin. */
public class Hooks {
    public static int exits;

    public static int times10(Shop shop, int x, Operation op) {
        return (Integer) op.call(shop, x) * 10;
    }

    public static int plus1000(Shop shop, int x, Operation op) {
        return (Integer) op.call(shop, x) + 1000;
    }

    public static int plusLocal(Shop shop, int x, Operation op, int sum) {
        return (Integer) op.call(shop, x) + sum;
    }

    public static int always500(Shop shop, int x) {
        return 500;
    }

    public static int inc(int v) {
        return v + 1;
    }

    public static int plus100(int v) {
        return v + 100;
    }

    public static int twice(int v) {
        return v * 2;
    }

    public static void writeTwice(Shop shop, int v, Operation op) {
        op.call(shop, v * 2);
    }

    public static Item shout(String s, Operation op) {
        return (Item) op.call(s + "!");
    }

    public static Item ask(Item item) {
        return new Item(item.name + "?");
    }

    public static boolean not(boolean v) {
        return !v;
    }

    public static void head(Shop shop, int n) {
        shop.log.append("P.head;");
    }

    public static void firstReturn(Shop shop, int n) {
        shop.log.append("P.return0;");
    }

    public static void tail(Shop shop, int n) {
        shop.log.append("P.tail;");
    }

    public static void exit() {
        exits++;
    }
}
