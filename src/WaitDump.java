// Turns a Java Flight Recorder file into one line per wait.
import java.nio.file.Path;
import java.time.Instant;
import java.util.Comparator;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.stream.Collectors;
import jdk.jfr.consumer.*;

public class WaitDump {
    static boolean own(RecordedFrame f) {
        String n = f.getMethod().getType().getName();
        return f.isJavaFrame() && !n.matches("(java|javax|jdk|sun|com\\.sun)\\..*") && !n.contains("$$Lambda");
    }

    /** Connections with a question that has not been answered yet. */
    static final Set<String> asked = new HashSet<>();

    static String peer(RecordedEvent e) {
        return e.getString("address") + ":" + e.getValue("port") + " " + (e.getThread() == null ? "" : e.getThread().getId());
    }

    static String kind(RecordedEvent e, String frames) {
        switch (e.getEventType().getName()) {
            case "jdk.SocketWrite", "jdk.SocketConnect": asked.add(peer(e)); return "network";
            // Either a new answer, or more of the same one.
            case "jdk.SocketRead": return asked.remove(peer(e)) ? "network" : "stream";
            case "jdk.FileRead", "jdk.FileWrite": return "disk";
            case "jdk.FileForce": return "save";
            case "jdk.ThreadSleep": return "sleep";
            case "jdk.JavaMonitorEnter": return "lock";
        }
        if (frames.contains("java.lang.Process")) return "process";
        if (frames.contains("net.http.")) return "network";
        if (frames.contains("locks.ReentrantLock.lock") || frames.contains("locks.ReentrantReadWriteLock")
            || frames.contains("Semaphore.acquire")) return "lock";
        return "threads";
    }

    public static void main(String[] args) throws Exception {
        StringBuilder out = new StringBuilder();
        // Java saves them thread by thread, not in order of time.
        List<RecordedEvent> events = RecordingFile.readAllEvents(Path.of(args[0]));
        events.sort(Comparator.comparing(RecordedEvent::getStartTime));
        {
            for (RecordedEvent e : events) {
                if (e.getStackTrace() == null || !e.getEventType().getName().startsWith("jdk.")) continue;
                List<RecordedFrame> all = e.getStackTrace().getFrames();
                List<RecordedFrame> mine = all.stream().filter(WaitDump::own).limit(4).toList();
                String frames = all.stream().takeWhile(f -> !own(f))
                    .map(f -> f.getMethod().getType().getName() + "." + f.getMethod().getName()).collect(Collectors.joining(" "));
                Instant s = e.getStartTime();
                double start = s.getEpochSecond() + s.getNano() / 1e9, end = start + e.getDuration().toNanos() / 1e9;
                String detail = e.hasField("port") && e.hasField("address") ? e.getString("address") + ":" + e.getValue("port")
                    : e.hasField("path") ? e.getString("path") : "";
                out.append(start).append('\t').append(end).append('\t')
                    .append(e.getThread() != null && "main".equals(e.getThread().getJavaName()) ? "main" : "").append('\t')
                    .append(kind(e, frames)).append('\t').append(detail);
                for (RecordedFrame f : mine) {
                    String type = f.getMethod().getType().getName();
                    int nested = type.indexOf('$');
                    out.append('\t').append((nested < 0 ? type : type.substring(0, nested)).replace('.', '/')).append(".java\t")
                        .append(f.getLineNumber()).append('\t').append(type.substring(type.lastIndexOf('.') + 1)).append('.').append(f.getMethod().getName());
                }
                out.append('\n');
            }
        }
        System.out.print(out);
    }
}
