package fx;

public class Hooks {
    public static boolean onTick(Target t, String who) {
        System.out.println("hook tick " + who);
        return who.equals("skip");
    }

    public static int onDamage(int ret, Target t, int amount) {
        return ret * 100 + amount;
    }

    public static long abs(long x) {
        return -1000;
    }

    public static long max(long a, long b, Target t) {
        return 7;
    }

    public static int hp(Target t) {
        return 99;
    }

    public static String greet(String r) {
        return r + "!";
    }

    public static int sign(int r) {
        return r * 10;
    }

    public static void loopEnd(Target t, int n) {
        System.out.println("loop end n=" + n);
    }
}
