package demo;

/**
 * A host that loads the patches itself: {@code System.load} of the
 * library, then {@link #init}, which hands the JVM (through JNI) and a
 * {@link Config} instance to the library.
 */
public class Host {
    /** Settings the library reads in its setup. */
    public static class Config {
        /** Whether to apply the hand-written {@code Shop} transform. */
        public final boolean editor;

        public Config(boolean editor) {
            this.editor = editor;
        }
    }

    /** Starts the patches. Implemented in the Rust library. */
    public static native void init(String options, Config config);
}
