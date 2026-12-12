package wo;

import java.util.ArrayList;
import java.util.List;

public class Main {
    public static void main(String[] args) {
        Shop s = new Shop();
        System.out.println("total " + s.total(2));
        System.out.println("label " + s.label("a"));
        System.out.println("size " + s.size(new ArrayList<>()) + " " + s.size(List.of("a", "b")));
        System.out.println("sell " + s.sell() + " sold " + Shop.sold());
        StringBuilder sb = new StringBuilder();
        s.log(sb);
        System.out.println("log " + sb);
    }
}
