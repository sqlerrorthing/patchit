package demo;

import java.io.BufferedReader;
import java.io.InputStreamReader;

/**
 * Prints what the patched classes do.
 *
 * <p>{@code Main} prints one report and exits. {@code Main wait} prints a
 * report without touching {@code Late}, then "READY", then a full report
 * for every "report" line read from stdin, until "quit".
 * {@code Main host <library>} prints a report, loads the library and
 * starts it through {@link Host#init}, then prints another report.
 */
public class Main {
    /** One report line; also called through JNI by native hosts. */
    public static String describe(String tag, boolean late) {
        Game g = new Game();
        g.damage(5);
        g.damage(100);
        StringBuilder sb = new StringBuilder(tag)
            .append(" hp=").append(g.hp)
            .append(" armor=").append(g.armor)
            .append(" alive=").append(g.isAlive())
            .append(" title=").append(g.title())
            .append(" max=").append(g.maxHp())
            .append(" price=").append(new Shop().price());
        if (late) {
            sb.append(" late=").append(new Late().value());
        }
        return sb.toString();
    }

    static void report(String tag, boolean late) {
        System.out.println(describe(tag, late));
        System.out.flush();
    }

    public static void main(String[] args) throws Exception {
        if (args.length == 0) {
            report("run", true);
            return;
        }
        if (args[0].equals("host")) {
            report("before", false);
            System.load(args[1]);
            Host.init("verbose", new Host.Config(false));
            report("after", true);
            return;
        }
        report("before", false);
        System.out.println("READY " + ProcessHandle.current().pid());
        System.out.flush();
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
        String line;
        while ((line = in.readLine()) != null) {
            if (line.equals("quit")) {
                break;
            }
            report(line, true);
        }
    }
}
