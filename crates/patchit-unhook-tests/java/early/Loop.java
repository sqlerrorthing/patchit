package early;

/** A patched method that runs for a long time. */
public class Loop implements Runnable {
    public volatile boolean stop;
    public volatile long steps;
    public volatile int last;
    public volatile Throwable error;

    @Override
    public void run() {
        try {
            while (!stop) {
                last = step(1);
                steps++;
                Thread.sleep(1);
            }
        } catch (Throwable t) {
            error = t;
        }
    }

    static int step(int x) {
        return x;
    }
}
