// Slow: asks for 100 prices, one after another. Needs wait_server.py.
import java.net.URI;

public class WaitBad {
    static int price(String port, int item) throws Exception {
        var connection = URI.create("http://127.0.0.1:" + port + "/" + item).toURL().openConnection();
        try (var answer = connection.getInputStream()) {
            return Integer.parseInt(new String(answer.readAllBytes()));
        }
    }

    public static void main(String[] args) throws Exception {
        int total = 0;
        for (int item = 0; item < 100; item++) {
            total += price(args[0], item);
        }
        System.out.println(total);
    }
}
