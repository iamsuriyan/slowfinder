// Slow algorithm: `contains` searches the whole list for every item.
import java.util.ArrayList;
import java.util.List;

public class GrowBad {
    static List<String> unique(int n) {
        List<String> seen = new ArrayList<>();
        for (int i = 0; i < n; i++) {
            String name = "user" + i;
            if (!seen.contains(name)) seen.add(name);
        }
        return seen;
    }

    public static void main(String[] args) {
        System.out.println(unique(Integer.parseInt(args[0])).size());
    }
}
