package uq;

public class Hooks {
    public static String initName(Object self) {
        return "named:" + ((Base) self).tag;
    }
}
