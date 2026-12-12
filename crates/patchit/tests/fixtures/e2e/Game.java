package e2e;

/** Target of the mixins in tests/e2e.rs. */
public class Game {
    public int hp = 20;
    public int ticks = 0;
    public String log = "";

    public void tick(int n) {
        ticks += n;
        log += "tick" + n + ";";
    }

    public int damage(int amount) {
        hp -= amount;
        return hp;
    }

    public int compute() {
        return helper(3) + 1;
    }

    public int helper(int x) {
        return x * 10;
    }

    public int maxHp() {
        return 100;
    }

    public String title() {
        return "Game";
    }

    public long scaled(long v) {
        return v;
    }

    public long scaledPlusOne(long v) {
        return scaled(v) + 1;
    }

    public String greet(String name) {
        return "hello " + name;
    }

    public int fail() {
        return 1;
    }
}
