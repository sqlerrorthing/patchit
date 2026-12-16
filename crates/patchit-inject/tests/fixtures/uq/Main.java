package uq;

import java.lang.reflect.Field;
import java.lang.reflect.Modifier;

public class Main {
    static String fields(Object o) throws Exception {
        StringBuilder sb = new StringBuilder();
        for (String n : new String[] {"kills", "big", "ratio", "flag", "label", "name", "empty"}) {
            Field f = o.getClass().getDeclaredField(n);
            f.setAccessible(true);
            sb.append(n).append('=').append(f.get(o));
            if (Modifier.isPrivate(f.getModifiers())) sb.append("(p)");
            sb.append(' ');
        }
        return sb.toString().trim();
    }

    public static void main(String[] args) throws Exception {
        System.out.println(fields(new Counter()));
        System.out.println(fields(new Counter(3)));
        if (args.length > 0) {
            // Final fields made mutable: reflection may write even the static one.
            Field limit = Counter.class.getDeclaredField("limit");
            Field token = Counter.class.getDeclaredField("TOKEN");
            limit.setAccessible(true);
            token.setAccessible(true);
            Counter c = new Counter(1);
            limit.setInt(c, 99);
            token.set(null, "tok");
            System.out.println("final " + Modifier.isFinal(limit.getModifiers()) + " "
                + Modifier.isFinal(token.getModifiers()) + " limit=" + c.limit + " token=" + Counter.TOKEN);
        }
    }
}
