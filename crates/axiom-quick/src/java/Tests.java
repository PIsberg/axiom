package axiom.quick;

import java.io.IOException;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Runs test classes with the JUnit that the project has, which is asked by reflection, since this
 * is compiled once for all of them. Each result is written as soon as it is there: a test can end
 * the JVM.
 */
public final class Tests {
    private final PrintWriter out;

    private Tests(PrintWriter out) {
        this.out = out;
    }

    /** The arguments are the kind of runner, a file with the tests and the file to write to. */
    public static void main(String[] args) throws Exception {
        List<String> wanted = Files.readAllLines(Paths.get(args[1]), StandardCharsets.UTF_8);
        try (PrintWriter out =
                new PrintWriter(Files.newBufferedWriter(Paths.get(args[2]), StandardCharsets.UTF_8))) {
            Tests tests = new Tests(out);
            try {
                if (args[0].equals("platform")) {
                    tests.runPlatform(wanted);
                } else {
                    tests.runJUnit4(wanted);
                }
                tests.say("end");
            } catch (InvocationTargetException e) {
                tests.say("broken", traceOf(e.getCause()));
            } catch (Exception | LinkageError e) {
                tests.say("broken", traceOf(e));
            }
        }
        // As Surefire does it: a thread that goes on is not waited for.
        System.exit(0);
    }

    private synchronized void say(String... parts) {
        StringBuilder line = new StringBuilder();
        for (String part : parts) {
            String text = part == null ? "" : part;
            text = text.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "").replace("\t", "\\t");
            line.append(line.length() == 0 ? "" : "\t").append(text);
        }
        out.println(line);
        out.flush();
    }

    private static String traceOf(Throwable thrown) {
        if (thrown == null) {
            return "";
        }
        StringWriter text = new StringWriter();
        thrown.printStackTrace(new PrintWriter(text));
        return text.toString();
    }

    private static Class<?> load(String name) throws ClassNotFoundException {
        return Class.forName(name, false, ClassLoader.getSystemClassLoader());
    }

    /** The methods of these names, those that are inherited as well. */
    private static List<Method> methodsOf(Class<?> type, String names) {
        List<Method> found = new ArrayList<>();
        for (Class<?> of = type; of != null && of != Object.class; of = of.getSuperclass()) {
            for (Method method : of.getDeclaredMethods()) {
                for (String name : names.split("[+]")) {
                    if (matches(method.getName(), name) && !method.isSynthetic()) {
                        found.add(method);
                    }
                }
            }
        }
        return found;
    }

    private static boolean matches(String name, String pattern) {
        StringBuilder regex = new StringBuilder();
        for (String part : pattern.split("[*]", -1)) {
            regex.append(regex.length() == 0 ? "" : ".*").append(java.util.regex.Pattern.quote(part));
        }
        return name.matches(regex.toString());
    }

    private void runPlatform(List<String> wanted) throws Exception {
        Class<?> selectors = load("org.junit.platform.engine.discovery.DiscoverySelectors");
        List<Object> selected = new ArrayList<>();
        for (String one : wanted) {
            int method = one.indexOf('#');
            if (method < 0) {
                selected.add(selectors.getMethod("selectClass", String.class).invoke(null, one));
                continue;
            }
            Class<?> type = load(one.substring(0, method));
            for (Method found : methodsOf(type, one.substring(method + 1))) {
                selected.add(
                        selectors
                                .getMethod("selectMethod", Class.class, Method.class)
                                .invoke(null, type, found));
            }
        }
        Class<?> builders = load("org.junit.platform.launcher.core.LauncherDiscoveryRequestBuilder");
        Object builder = builders.getMethod("request").invoke(null);
        builders.getMethod("selectors", List.class).invoke(builder, selected);
        Object request = builders.getMethod("build").invoke(builder);
        Class<?> requests = load("org.junit.platform.launcher.LauncherDiscoveryRequest");
        Class<?> listeners = load("org.junit.platform.launcher.TestExecutionListener");
        Object launcher =
                load("org.junit.platform.launcher.core.LauncherFactory").getMethod("create").invoke(null);
        Object ours =
                Proxy.newProxyInstance(
                        Tests.class.getClassLoader(), new Class<?>[] {listeners}, this::heard);
        Object all = java.lang.reflect.Array.newInstance(listeners, 1);
        java.lang.reflect.Array.set(all, 0, ours);
        load("org.junit.platform.launcher.Launcher")
                .getMethod("execute", requests, all.getClass())
                .invoke(launcher, request, all);
    }

    private final Map<String, String> classes = new ConcurrentHashMap<>();

    /** What the launcher tells a listener. */
    private Object heard(Object proxy, Method method, Object[] args) throws Exception {
        switch (method.getName()) {
            case "equals":
                return proxy == args[0];
            case "hashCode":
                return System.identityHashCode(proxy);
            case "toString":
                return "axiom";
            case "dynamicTestRegistered":
            case "executionStarted":
                classOf(args[0]);
                return null;
            case "executionSkipped":
                say("skipped", classOf(args[0]), nameOf(args[0]), (String) args[1]);
                return null;
            case "executionFinished":
                Object status = asked(args[1], "getStatus");
                boolean isTest = (Boolean) asked(args[0], "isTest");
                if (status.toString().equals("FAILED")) {
                    Optional<?> thrown = (Optional<?>) asked(args[1], "getThrowable");
                    Throwable why = (Throwable) thrown.orElse(null);
                    say("failed", classOf(args[0]), nameOf(args[0]), traceOf(why));
                } else if (isTest) {
                    String how = status.toString().equals("SUCCESSFUL") ? "passed" : "skipped";
                    say(how, classOf(args[0]), nameOf(args[0]), "");
                }
                return null;
            default:
                return null;
        }
    }

    private static Object asked(Object of, String name) throws Exception {
        return of.getClass().getMethod(name).invoke(of);
    }

    private static String nameOf(Object identifier) throws Exception {
        Optional<?> source = (Optional<?>) asked(identifier, "getSource");
        String shown = (String) asked(identifier, "getDisplayName");
        if (source.isPresent() && source.get().getClass().getSimpleName().equals("MethodSource")) {
            String method = (String) asked(source.get(), "getMethodName");
            return shown.startsWith(method) ? shown : method + " " + shown;
        }
        return shown;
    }

    /** The class that a test is in. A dynamic one says it only through the one that made it. */
    private String classOf(Object identifier) throws Exception {
        String id = (String) asked(identifier, "getUniqueId");
        String known = classes.get(id);
        if (known != null) {
            return known;
        }
        Optional<?> source = (Optional<?>) asked(identifier, "getSource");
        String found = "";
        if (source.isPresent()
                && source.get().getClass().getSimpleName().matches("MethodSource|ClassSource")) {
            found = (String) asked(source.get(), "getClassName");
        } else {
            Optional<?> parent = (Optional<?>) asked(identifier, "getParentId");
            found = parent.isPresent() ? classes.getOrDefault((String) parent.get(), "") : "";
        }
        classes.put(id, found);
        return found;
    }

    private void runJUnit4(List<String> wanted) throws Exception {
        Class<?> cores = load("org.junit.runner.JUnitCore");
        Class<?> requests = load("org.junit.runner.Request");
        for (String one : wanted) {
            int at = one.indexOf('#');
            Class<?> type = load(at < 0 ? one : one.substring(0, at));
            List<Object> all = new ArrayList<>();
            if (at < 0) {
                all.add(requests.getMethod("aClass", Class.class).invoke(null, type));
            } else {
                for (Method method : methodsOf(type, one.substring(at + 1))) {
                    all.add(
                            requests.getMethod("method", Class.class, String.class)
                                    .invoke(null, type, method.getName()));
                }
            }
            int ran = 0;
            int skipped = 0;
            int failed = 0;
            for (Object request : all) {
                Object core = cores.getConstructor().newInstance();
                Object result = cores.getMethod("run", requests).invoke(core, request);
                ran += (Integer) asked(result, "getRunCount");
                skipped += (Integer) asked(result, "getIgnoreCount");
                for (Object failure : (List<?>) asked(result, "getFailures")) {
                    failed++;
                    String header = (String) asked(failure, "getTestHeader");
                    say("failed", type.getName(), header, (String) asked(failure, "getTrace"));
                }
            }
            for (int i = 0; i < ran - failed; i++) {
                say("passed", type.getName(), "", "");
            }
            for (int i = 0; i < skipped; i++) {
                say("skipped", type.getName(), "", "");
            }
        }
    }
}
