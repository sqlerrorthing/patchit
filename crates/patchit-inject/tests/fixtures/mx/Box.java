package mx;

public class Box {
    public String v;

    public Box(int i) {
        v = "i" + i;
    }

    public Box(String s) {
        v = "s" + s;
    }

    @Override
    public String toString() {
        return v;
    }
}
