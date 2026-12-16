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

    public int attack(int base) {
        return power(base) * 2;
    }

    private int power(int b) {
        return b + 1;
    }

    public void heal() {
        addHp(5);
    }

    private void addHp(int n) {
        hp += n;
    }

    public int bonus() {
        return helper(2) + new StringBuilder("ab").length();
    }

    public void spend(int n) {
        addHp(-n);
    }

    public int otherHelper(Game other) {
        return other.helper(1) + other.hp;
    }

    public int stored() {
        int v = helper(4);
        return v + ticks;
    }

    public int fail() {
        return 1;
    }
}
