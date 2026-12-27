package late;

/** An interface: natives go to a bridge class even while it loads. */
public interface Greeter {
    default String greet() {
        return "hi";
    }
}
