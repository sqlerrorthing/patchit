package demo;

import java.io.BufferedReader;
import java.io.InputStreamReader;

/**
 * Prints what the patched classes do.
 *
 * <p>{@code Main} prints one report and exits. {@code Main wait} prints a
 * report without touching {@code Late}, then "READY", then a full report
 * for every "report" line read from stdin, until "quit".
 */
public class Main {
    static void report(String tag, boolean late) {
        Game g = new Game();
        g.damage(5);
        g.damage(100);
        StringBuilder sb = new StringBuilder(tag)
            .append(" hp=").append(g.hp)
            .append(" alive=").append(g.isAlive())
            .append(" title=").append(g.title())
            .append(" max=").append(g.maxHp())
            .append(" price=").append(new Shop().price());
        if (late) {
            sb.append(" late=").append(new Late().value());
        }
        System.out.println(sb);
        System.out.flush();
    }

    public static void main(String[] args) throws Exception {
        if (args.length == 0) {
            report("run", true);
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
