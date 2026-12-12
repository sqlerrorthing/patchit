package wo;

import java.util.List;
import patchit.runtime.Operation;

public class Hooks {
    public static int price(Shop recv, int qty, Operation op, Shop self) throws Throwable {
        // call the original with another argument
        return (Integer) op.call(recv, qty + 1) + 1000;
    }

    public static String tag(String s, Operation op) throws Throwable {
        return (String) op.call(op.call(s));
    }

    public static int size(List<String> l, Operation op) throws Throwable {
        if (l.isEmpty()) {
            return -1;
        }
        return (Integer) op.call(l);
    }

    public static int readStock(Shop recv, Operation op) throws Throwable {
        return (Integer) op.call(recv) * 100;
    }

    public static void writeStock(Shop recv, int v, Operation op) throws Throwable {
        op.call(recv, v + 1);
    }

    public static void writeSold(int v, Operation op) throws Throwable {
        op.call(v + 10);
    }


    public static void note(Shop recv, StringBuilder sb, Operation op) throws Throwable {
        Object r = op.call(recv, sb);
        sb.append(r == null ? "null" : "nonnull");
    }
}
