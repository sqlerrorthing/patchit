package mx;

public class Cart {
    int count = 2;
    String name;
    final StringBuilder log = new StringBuilder();

    public Cart(String name) {
        this.name = name;
    }

    int base(int x) {
        return x * 10;
    }

    /** ModifyExpressionValue: a call (two handlers), a field read, a constant. */
    public int price(int x) {
        return base(x) + count + 7;
    }

    /** ModifyExpressionValue: `new Box(int)` only. */
    public String boxes() {
        return new Box(1) + "," + new Box("s");
    }

    /** WrapWithCondition: a void call (two conditions) and a field write. */
    public void record(String s) {
        note(s);
        count = count + 1;
    }

    void note(String s) {
        log.append(s).append(';');
    }

    /** ModifyReceiver: a call with an argument and a field read. */
    public String describe(Cart c) {
        return c.label("!") + c.name;
    }

    String label(String suffix) {
        return name + suffix;
    }

    /** INVOKE_ASSIGN. */
    public int assign() {
        int w = base(2);
        log.append("w=").append(w).append(';');
        return w;
    }

    /** Slice + ordinal. */
    public int sliced() {
        int a = base(1);
        int b = base(2);
        int c = base(3);
        return a + b + c;
    }
}
