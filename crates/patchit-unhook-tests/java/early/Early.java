package early;

/** Loaded before the library. */
public class Early {
    public int hp = 20;

    public int value(int x) {
        return x + 1;
    }

    public String name() {
        return part("early");
    }

    static String part(String s) {
        return s + ".";
    }

    /** Patched: tries to unhook in the handler. */
    public String unhook() {
        return "no";
    }

    /** Patched: the handler sleeps. */
    public int slow() {
        return 1;
    }

    /** Bound by the host, not by patchit. */
    public static native int own();
}
