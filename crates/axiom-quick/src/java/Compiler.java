package axiom.quick;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;
import javax.tools.JavaCompiler;
import javax.tools.ToolProvider;

/**
 * The compiler of this JDK, asked as often as somebody has a question, since the second one takes
 * a third of the first. A question is a file with one argument a line, and what the compiler says
 * goes into the file of that name with `.said` behind it.
 */
public final class Compiler {
    private Compiler() {}

    public static void main(String[] args) throws IOException {
        JavaCompiler compiler = ToolProvider.getSystemJavaCompiler();
        System.out.println("axiom-quick " + (compiler == null ? "none" : "ready"));
        BufferedReader in =
                new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        for (String line = in.readLine(); line != null; line = in.readLine()) {
            Path question = Paths.get(line);
            List<String> arguments = Files.readAllLines(question, StandardCharsets.UTF_8);
            int exit;
            try (OutputStream said = Files.newOutputStream(Paths.get(line + ".said"))) {
                exit = compiler.run(null, said, said, arguments.toArray(new String[0]));
            }
            System.out.println("axiom-quick " + exit);
        }
    }
}
