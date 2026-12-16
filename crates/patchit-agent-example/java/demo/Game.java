package demo;

/** Patched by GameMixin. */
public class Game {
    public int hp = 20;
    /** Final, but GameMixin makes it mutable and changes it. */
    public final int armor;

    public Game() {
        armor = 1;
    }

    public void damage(int amount) {
        hp -= amount;
    }

    public boolean isAlive() {
        return hp > 0;
    }

    public String title() {
        return format("game");
    }

    static String format(String s) {
        return "<" + s + ">";
    }

    public int maxHp() {
        return 100;
    }
}
