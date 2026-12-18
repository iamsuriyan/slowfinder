// Slow: the `if` depends on random data, so the CPU keeps guessing wrong.
import java.util.Random;

public class Branches {
    static int split(int[] v, int[] low, int[] high) {
        int a = 0, b = 0;
        for (int i = 0; i < v.length; i++) {
            if (v[i] < 500) {
                low[a++] = v[i];
            } else {
                high[b++] = v[i];
            }
        }
        return a;
    }

    public static void main(String[] args) {
        Random random = new Random(1);
        int[] v = new int[1_000_000], low = new int[v.length], high = new int[v.length];
        for (int i = 0; i < v.length; i++) v[i] = random.nextInt(1000);
        long total = 0;
        for (int k = 0; k < 500; k++) total += split(v, low, high);
        System.out.println(total);
    }
}
