package uq;

public class Counter extends Base {
    int x;

    public Counter() {
        this(7);
    }

    public Counter(int x) {
        // An object created for the super call's argument.
        super(new StringBuilder("t").append(x).toString());
        this.x = x;
    }
}
