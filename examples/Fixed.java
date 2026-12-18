// Same work as Wasted.java, with price in its own array.
public class Fixed {
    static class Order {
        long id, customer, quantity;
        double discount, weight;
        
        Order(int i) { id = i; customer = i % 1000; quantity = i % 9; discount = i; weight = i; }
    }

    static long totalPrice(int[] prices) {
        long sum = 0;
        for (int price : prices) {
            sum += price;
        }
        return sum;
    }

    public static void main(String[] args) {
        Order[] orders = new Order[4_000_000];
        int[] prices = new int[orders.length];
        for (int i = 0; i < orders.length; i++) { orders[i] = new Order(i); prices[i] = i % 10; }
        long total = 0;
        for (int k = 0; k < 200; k++) total += totalPrice(prices);
        System.out.println(total);
    }
}
