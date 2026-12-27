package late;

public class Driver {
    public static String describe() {
        Late l = new Late(3);
        return l.value() + "," + l.value() + "," + l.text(1) + "," + l.nested(5) + ","
            + new Greeter() {}.greet();
    }
}
