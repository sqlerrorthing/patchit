package late;

/** Patched while it loads: gets natives and fields. */
public class Late {
    private int own = 7;
    public final int armor;

    public Late(int armor) {
        this.armor = armor;
    }

    public int value() {
        return own + armor;
    }

    /** A chain of StringBuilder calls (this is compiled for Java 8). */
    public String text(int n) {
        return "n=" + n + ";" + own;
    }

    static int twice(int x) {
        return x * 2;
    }

    public int nested(int x) {
        return twice(x);
    }
}
