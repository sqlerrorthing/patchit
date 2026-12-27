package early;

import java.net.URL;
import java.net.URLClassLoader;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

public class Main {
    /** One per round; the classes of each are loaded in that round. */
    static final List<ClassLoader> LOADERS = new ArrayList<>();
    static final List<Thread> THREADS = new ArrayList<>();
    static volatile boolean busy;
    static volatile Throwable error;
    static volatile long calls;
    static Loop loop;

    static String late(ClassLoader l) throws Exception {
        return (String) l.loadClass("late.Driver").getMethod("describe").invoke(null);
    }

    static ClassLoader loader(String dir) throws Exception {
        return new URLClassLoader(new URL[] {Path.of(dir).toUri().toURL()}, null);
    }

    /** Early classes, then the late ones of every round so far. */
    public static String describe() throws Exception {
        Early e = new Early();
        StringBuilder sb = new StringBuilder();
        sb.append(e.value(1)).append(' ').append(e.value(2)).append(' ').append(e.name());
        sb.append(' ').append(Early.own());
        for (ClassLoader l : LOADERS) {
            sb.append(" | ").append(late(l));
        }
        return sb.toString();
    }

    public static void load(String dir) throws Exception {
        LOADERS.add(loader(dir));
    }

    public static String tryUnhook() {
        return new Early().unhook();
    }

    static Thread start(Runnable r, String name) {
        Thread t = new Thread(r, name);
        t.setDaemon(true);
        t.start();
        THREADS.add(t);
        return t;
    }

    public static void startSlow() {
        start(() -> new Early().slow(), "slow");
    }

    /** The same in a virtual thread, if the JVM has them. */
    public static void startSlowVirtual() throws Exception {
        Runnable r = () -> new Early().slow();
        try {
            THREADS.add((Thread) Thread.class.getMethod("startVirtualThread", Runnable.class)
                .invoke(null, r));
        } catch (NoSuchMethodException e) {
            startSlow();
        }
    }

    public static void startLoop() throws Exception {
        loop = new Loop();
        start(loop, "looping");
        while (loop.steps < 5) {
            Thread.sleep(1);
        }
    }

    public static String stopLoop() throws Exception {
        loop.stop = true;
        join();
        return loop.last + " " + loop.error;
    }

    /** Threads that call patched methods and load patched classes. */
    public static void startBusy(String dir) {
        busy = true;
        for (int i = 0; i < 3; i++) {
            start(() -> {
                try {
                    Early e = new Early();
                    while (busy) {
                        int v = e.value(1);
                        String n = e.name();
                        if ((v != 2 && v != 102) || !n.toLowerCase().startsWith("early.")) {
                            throw new IllegalStateException(v + " " + n);
                        }
                        calls++;
                    }
                } catch (Throwable t) {
                    error = t;
                }
            }, "busy" + i);
        }
        start(() -> {
            try {
                while (busy) {
                    late(loader(dir));
                    Thread.sleep(1);
                }
            } catch (Throwable t) {
                error = t;
            }
        }, "loading");
    }

    public static String stopBusy() throws Exception {
        busy = false;
        join();
        return String.valueOf(error);
    }

    static void join() throws Exception {
        for (Thread t : THREADS) {
            t.join();
        }
        THREADS.clear();
    }

    public static void gc() {
        System.gc();
    }
}
