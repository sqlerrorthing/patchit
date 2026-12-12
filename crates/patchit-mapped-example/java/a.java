// net.demo.Game, as an obfuscator would ship it. Compiled into ../classes:
//   javac --release 8 -d classes java/*.java
public class a {
    public int a = 20;
    public String b = "";

    public void a(int n) {
        b += "tick" + n + ";";
    }

    public int a() {
        return 7 * 3;
    }

    public int a(b p) {
        return p.a() + 1;
    }

    public static a b() {
        return new a();
    }
}
