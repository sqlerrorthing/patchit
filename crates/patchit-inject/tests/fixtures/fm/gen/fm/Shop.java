package fm;

/** The game class, before any mod. */
public class Shop {
    public int hp = 10;
    public final StringBuilder log = new StringBuilder();

    public int price(int x) {
        return x * 2;
    }

    public static int tax(int x) {
        return x + 100;
    }

    public void tick(int n) {
        if (n < 0) {
            return;
        }
        log.append("tick").append(n).append(';');
    }

    public int early(int n) {
        if (n == 1) {
            return 10;
        }
        if (n == 2) {
            return 20;
        }
        return 30;
    }

    public int redirected(int x) {
        return price(x) + 1;
    }

    public int wrapped(int x) {
        return price(x) + 1;
    }

    public int both(int x) {
        return price(x) + 1;
    }

    public int twice(int x) {
        int a = price(x);
        int b = price(x + 1);
        return a * 1000 + b;
    }

    public int readField() {
        return hp + 1;
    }

    public void writeField(int v) {
        hp = v;
    }

    public int statics(int x) {
        return tax(x) + 1;
    }

    public String made(String s) {
        return new Item(s).name;
    }

    public String madeWrapped(String s) {
        return new Item(s).name;
    }

    public int constants(int x) {
        int y = x + 1;
        return y * 3 + 1;
    }

    public int overwritten(int x) {
        return price(x) + 1;
    }

    public int wrappedMethod(int x) {
        return price(x) + 1;
    }

    public int locals(int x) {
        int sum = 0;
        for (int i = 0; i < x; i++) {
            sum += price(i);
        }
        return sum;
    }

    public int conditional(int x) {
        writeField(x);
        writeField(x + 1);
        return hp;
    }

    public boolean isText(Object o) {
        return o instanceof String;
    }

    public int cancellable(int x) {
        return price(x) + 1;
    }
}
