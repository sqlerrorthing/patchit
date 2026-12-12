package fx;

public class Target {
    static int counter;
    private int hp = 20;

    public int readHp() {
        return this.hp;
    }

    public int rawHp() {
        return hp;
    }

    public int damage(int amount) {
        hp -= amount;
        return hp;
    }

    public void tick(String who) {
        counter++;
        System.out.println("tick " + who + " " + counter);
    }

    public long compute(long x) {
        long a = Math.abs(x);
        long b = Math.max(a, 10L);
        return a + b;
    }

    public static String greet(String name) {
        return "hello " + name;
    }

    public int sign(int v) {
        if (v > 0) {
            return 1;
        }
        if (v < 0) {
            return -1;
        }
        return 0;
    }

    public int loop(int n) {
        int s = 0;
        for (int i = 0; i < n; i++) {
            s += i;
        }
        return s;
    }
}
