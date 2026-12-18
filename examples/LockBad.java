// Slow: eight threads, but each one does its slow work while holding the lock.
import java.util.ArrayList;
import java.util.List;

public class LockBad {
    static final List<Integer> results = new ArrayList<>();

    static void add(int item) throws InterruptedException {
        synchronized (results) {
            Thread.sleep(2); // stands for slow work
            results.add(item);
        }
    }

    public static void main(String[] args) throws Exception {
        List<Thread> threads = new ArrayList<>();
        for (int t = 0; t < 8; t++) {
            threads.add(new Thread(() -> {
                try {
                    for (int i = 0; i < 30; i++) add(i);
                } catch (InterruptedException e) {
                    throw new RuntimeException(e);
                }
            }));
        }
        for (Thread t : threads) t.start();
        for (Thread t : threads) t.join();
        System.out.println(results.size());
    }
}
