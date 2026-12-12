import java.nio.file.*;
import java.util.*;
import java.util.stream.*;
import jdk.internal.classfile.Classfile;
import jdk.internal.classfile.ClassModel;

/// Runs the JDK's Java port of the HotSpot verifier (jdk.internal.classfile,
/// JDK 21) over every .class file under the given directory and prints the
/// errors. Exit code 1 if any class fails.
public class Verify {
    public static void main(String[] args) throws Exception {
        List<Path> files;
        try (Stream<Path> s = Files.walk(Path.of(args[0]))) {
            files = s.filter(p -> p.toString().endsWith(".class")).sorted().toList();
        }
        int bad = 0;
        for (Path p : files) {
            ClassModel m = Classfile.parse(Files.readAllBytes(p));
            List<VerifyError> errs = m.verify(null);
            if (!errs.isEmpty()) {
                bad++;
                System.out.println(p + ":");
                for (VerifyError e : errs) System.out.println("  " + e.getMessage());
            }
        }
        System.out.println("verified " + files.size() + " classes, " + bad + " failed");
        System.exit(bad == 0 ? 0 : 1);
    }
}
