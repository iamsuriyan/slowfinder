// One big answer that arrives slowly, read in pieces. Needs wait_server.py.
import java.net.Socket;

public class WaitStream {
    public static void main(String[] args) throws Exception {
        try (Socket server = new Socket("127.0.0.1", Integer.parseInt(args[0]))) {
            server.getOutputStream().write("GET /big HTTP/1.0\r\n\r\n".getBytes());
            byte[] part = new byte[65536];
            int size = 0;
            for (int n; (n = server.getInputStream().read(part)) > 0; ) size += n;
            System.out.println(size > 50000);
        }
    }
}
