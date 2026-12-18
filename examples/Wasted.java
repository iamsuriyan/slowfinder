// Bad layout in Java: only `price` is read from each order object.
public class Wasted {
    static class Order {
        long id, customer, quantity;
        double discount, weight;
        int price;
        Order(int i) { id = i; customer = i % 1000; quantity = i % 9; discount = i; weight = i; price = i % 10; }
    }

    static long totalPrice(Order[] orders) {
        long sum = 0;
        for (Order order : orders) {
            sum += order.price;
        }
        return sum;
    }

    public static void main(String[] args) {
        Order[] orders = new Order[4_000_000];
        for (int i = 0; i < orders.length; i++) orders[i] = new Order(i);
        long total = 0;
        for (int k = 0; k < 200; k++) total += totalPrice(orders);
        System.out.println(total);
    }
}
