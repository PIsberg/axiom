package axiom.quick;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.PrintWriter;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.lang.management.ManagementFactory;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardOpenOption;
import java.security.CodeSource;
import java.security.ProtectionDomain;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Properties;
import java.util.Set;
import java.util.jar.JarFile;

/**
 * Writes down how a build started the JVM that it runs its tests in. It rides along in every JVM
 * of the build and says something only in one that loads JUnit. Nothing of the program is changed.
 */
public final class Watch implements ClassFileTransformer {
    private static final String PLATFORM = "org/junit/platform/";

    private final Path to;
    /** What Surefire tells JUnit by a file, which is gone when the tests have run. */
    private static final String[] SETTINGS = {
        "groups", "excludegroups", "includejunit5engines", "excludejunit5engines", "configurationParameters",
        "forkNumber", "forkTestSet"
    };

    private final Map<String, String> before = properties();
    private final Map<String, String> settings = settings();
    private final Set<String> jars = new HashSet<>();
    private boolean hasSaid;
    private boolean hasEnd;

    private Watch(Path to) {
        this.to = to;
    }

    /** The argument is the directory to write to. */
    public static void premain(String argument, Instrumentation jvm) {
        String name = ProcessHandle.current().pid() + "-" + System.nanoTime() + ".jvm";
        jvm.addTransformer(new Watch(Paths.get(argument).resolve(name)), false);
    }

    /** Null when there is such a file and it was not found. */
    private static Map<String, String> settings() {
        Map<String, String> all = new HashMap<>();
        String command = System.getProperty("sun.java.command", "");
        String start = command.contains("ForkedBooter ") ? "ForkedBooter " : ".jar ";
        int at = command.indexOf(start);
        if (at < 0 || !command.contains("surefirebooter") && !command.contains("ForkedBooter ")) {
            return all;
        }
        // A directory, which can have spaces in its name, and three or four files in it.
        String[] parts = command.substring(at + start.length()).split(" ");
        for (int files = 3; files <= 4 && files < parts.length; files++) {
            String directory = String.join(" ", Arrays.copyOf(parts, parts.length - files));
            Path file = Paths.get(directory, parts[parts.length - files + 1]);
            Properties told = new Properties();
            try (InputStream in = Files.newInputStream(file)) {
                told.load(in);
            } catch (IOException | RuntimeException e) {
                continue;
            }
            if (told.containsKey("providerConfiguration")) {
                for (String name : SETTINGS) {
                    String value = told.getProperty(name, "");
                    if (!value.trim().isEmpty()) {
                        all.put(name, value);
                    }
                }
                return all;
            }
        }
        return null;
    }

    private static Map<String, String> properties() {
        Map<String, String> all = new HashMap<>();
        for (String name : System.getProperties().stringPropertyNames()) {
            all.put(name, System.getProperty(name));
        }
        return all;
    }

    @Override
    public byte[] transform(
            ClassLoader loader,
            String name,
            Class<?> redefined,
            ProtectionDomain domain,
            byte[] bytes) {
        try {
            if (name != null && name.startsWith(PLATFORM)) {
                seen(name.startsWith(PLATFORM + "launcher/") ? "platform" : null, domain);
            } else if (name != null && name.startsWith("org/junit/runner/")) {
                seen("junit4", null);
            }
        } catch (IOException | RuntimeException e) {
            // What is not written down is not known, and nobody goes by that.
        }
        return null;
    }

    /**
     * All that the JVM was given. Surefire gives it one jar that names the others, and has what
     * runs the tests behind theirs: an engine for JUnit 4 is there and nowhere in the project.
     */
    private Set<String> classPath() throws IOException {
        Set<String> all = new LinkedHashSet<>();
        // Surefire sets this to the path of the tests later.
        for (String entry : before.get("java.class.path").split(File.pathSeparator)) {
            Path path = Paths.get(entry);
            if (!path.getFileName().toString().startsWith("surefirebooter")) {
                all.add(entry);
                continue;
            }
            try (JarFile jar = new JarFile(path.toFile())) {
                String named = jar.getManifest().getMainAttributes().getValue("Class-Path");
                for (String one : named == null ? new String[0] : named.trim().split(" +")) {
                    all.add(Paths.get(path.toUri().resolve(one)).toString());
                }
            }
        }
        return all;
    }

    private synchronized void seen(String runner, ProtectionDomain domain) throws IOException {
        StringBuilder text = new StringBuilder();
        if (runner != null && !hasSaid) {
            hasSaid = true;
            line(text, "runner", runner);
            line(text, "home", System.getProperty("java.home"));
            line(text, "version", System.getProperty("java.specification.version"));
            line(text, "directory", before.get("user.dir"));
            for (String argument : ManagementFactory.getRuntimeMXBean().getInputArguments()) {
                line(text, "argument", argument);
            }
            String path = System.getProperty("surefire.test.class.path");
            line(text, "path", path != null ? path : System.getProperty("java.class.path"));
            if (settings == null) {
                line(text, "unknown", "");
            } else {
                for (Map.Entry<String, String> one : settings.entrySet()) {
                    line(text, "setting", one.getKey() + "=" + one.getValue());
                }
            }
            for (String entry : classPath()) {
                line(text, "jar", entry);
            }
            Map<String, String> now = properties();
            for (Map.Entry<String, String> one : now.entrySet()) {
                if (!one.getValue().equals(before.get(one.getKey()))) {
                    line(text, "property", one.getKey() + "=" + one.getValue());
                }
            }
            for (Map.Entry<String, String> one : System.getenv().entrySet()) {
                line(text, "environment", one.getKey() + "=" + one.getValue());
            }
        }
        CodeSource source = domain == null ? null : domain.getCodeSource();
        if (source != null && source.getLocation() != null && jars.add(source.getLocation().toString())) {
            line(text, "jar", Paths.get(java.net.URI.create(source.getLocation().toString())).toString());
        }
        if (text.length() > 0) {
            write(text);
        }
        if (runner != null && !hasEnd) {
            hasEnd = true;
            Runtime.getRuntime().addShutdownHook(new Thread(this::end));
        }
    }

    /** A JVM that was killed, or that ended itself in the middle of a test, does not get here. */
    private synchronized void end() {
        try {
            StringBuilder text = new StringBuilder();
            line(text, "end", "");
            write(text);
        } catch (IOException e) {
            // Then it looks like one that was killed.
        }
    }

    private void write(StringBuilder text) throws IOException {
        try (PrintWriter out =
                new PrintWriter(
                        Files.newBufferedWriter(
                                to,
                                StandardCharsets.UTF_8,
                                StandardOpenOption.CREATE,
                                StandardOpenOption.APPEND))) {
            out.print(text);
        }
    }

    private static void line(StringBuilder text, String name, String value) {
        value = value == null ? "" : value;
        value = value.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r");
        text.append(name).append('\t').append(value).append('\n');
    }
}
