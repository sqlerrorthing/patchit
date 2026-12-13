package demo;

/** Patched by LateMixin; in the attach test it is loaded only after the agent. */
public class Late {
    public int value() {
        return 1;
    }
}
