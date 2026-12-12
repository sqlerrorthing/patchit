package ex;

public class Main {
    public static void main(String[] args) {
        Subject s = new Subject(4);
        System.out.println("score " + s.score(3) + " " + s.score(-1));
        System.out.println("title " + s.title());
        System.out.println("area " + s.area(2));
        System.out.println("join " + s.callJoin());
        System.out.println("legacy " + s.legacy(2));
        s.hello();
        System.out.println("param " + s.param(5));
        System.out.println("log " + s.log);
    }
}
