package axiom.record;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.PrintWriter;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.lang.invoke.MethodHandles;
import java.lang.reflect.Field;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.CodeSource;
import java.security.ProtectionDomain;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.Consumer;

/**
 * Writes down which methods of a project ran in this process.
 *
 * <p>Each method of a class that comes from below the project sets one flag before all it does.
 * The few methods of the JDK that everybody opens a file with hand over its name, since a test
 * can read what it does not run. Nothing else changes, and there is no library that does this:
 * it would be on the class path of the tests as well.
 *
 * <p>The flags are in a class of their own that is defined in {@code java.base}. That is the
 * one module that every other reads and that every class loader asks for, so nothing has to be
 * opened for it that a test could notice.
 *
 * <p>A process says that it began, and what it ran when it ends. One that only began was
 * killed, and nobody knows what it ran. {@code axiom record} puts the answers together.
 */
public final class Ran implements ClassFileTransformer {
    private static final String HOLDER = "java/io/AxiomRan";
    private static final int CHUNK = 4096;
    /** In parts, so that one can be added while others are written to. */
    private static final boolean[][] RAN = new boolean[1 << 14][];
    /** For a process that cannot say all that it ran. */
    private static final String UNKNOWN = "\t\t?\t";
    private static final List<String> METHODS = new ArrayList<>();
    private static final Map<String, Boolean> READ = new ConcurrentHashMap<>();
    /** What opens a file or finds a class file, and which argument says where that is. */
    private static final Map<String, Map<String, Integer>> OPENS =
            Map.of(
                    "java/lang/ClassLoader",
                    Map.of(
                            "getResource(Ljava/lang/String;)Ljava/net/URL;", 1,
                            "getResources(Ljava/lang/String;)Ljava/util/Enumeration;", 1),
                    "java/io/FileInputStream",
                    Map.of("<init>(Ljava/io/File;)V", 1),
                    "java/io/RandomAccessFile",
                    Map.of("<init>(Ljava/io/File;Ljava/lang/String;)V", 1),
                    "java/io/File",
                    Map.of("list()[Ljava/lang/String;", 0, "listFiles()[Ljava/io/File;", 0),
                    "java/nio/channels/FileChannel",
                    Map.of(
                            "open(Ljava/nio/file/Path;Ljava/util/Set;[Ljava/nio/file/attribute/FileAttribute;)Ljava/nio/channels/FileChannel;",
                            0),
                    "java/nio/file/Files",
                    Map.of(
                            "newInputStream(Ljava/nio/file/Path;[Ljava/nio/file/OpenOption;)Ljava/io/InputStream;", 0,
                            "newByteChannel(Ljava/nio/file/Path;Ljava/util/Set;[Ljava/nio/file/attribute/FileAttribute;)Ljava/nio/channels/SeekableByteChannel;", 0,
                            "newDirectoryStream(Ljava/nio/file/Path;)Ljava/nio/file/DirectoryStream;", 0,
                            "newDirectoryStream(Ljava/nio/file/Path;Ljava/lang/String;)Ljava/nio/file/DirectoryStream;", 0,
                            "newDirectoryStream(Ljava/nio/file/Path;Ljava/nio/file/DirectoryStream$Filter;)Ljava/nio/file/DirectoryStream;", 0));

    private final Instrumentation jvm;
    private final Path root;
    /** The packages of the project, which can be installed and used from somewhere else. */
    private final Set<String> packages;
    private final Map<String, String> places = new ConcurrentHashMap<>();

    private Ran(Instrumentation jvm, Path root, Set<String> packages) {
        this.jvm = jvm;
        this.root = root;
        this.packages = packages;
    }

    private static void hit(int method) {
        RAN[method >> 12][method & (CHUNK - 1)] = true;
    }

    /** Something is about to be opened. This runs in the middle of the JDK, so it does little. */
    private static void seen(Object what) {
        String name;
        if (what instanceof String) {
            name = (String) what;
            // The name of a resource. One that is no class is found as a file.
            if (!name.endsWith(".class")) {
                return;
            }
            name = "class " + name;
        } else if (what instanceof File) {
            name = ((File) what).getPath();
            // Every class that is loaded is opened like this.
            if (name.endsWith(".class") || name.endsWith(".jar")) {
                return;
            }
        } else if (what != null && what.getClass().getName().startsWith("sun.nio.fs.")) {
            name = what.toString();
        } else {
            return;
        }
        READ.put(name, true);
    }

    /** The argument is the directory to write to, a bar, and the project. */
    public static void premain(String argument, Instrumentation jvm) throws IOException {
        int bar = argument.indexOf('|');
        Path to = Paths.get(argument.substring(0, bar));
        Path root = Paths.get(argument.substring(bar + 1)).toRealPath();
        StringBuilder who = new StringBuilder();
        ProcessHandle process = ProcessHandle.current();
        while (process != null && who.length() < 4096) {
            long start = process.info().startInstant().map(i -> i.toEpochMilli()).orElse(0L);
            who.append(process.pid()).append('@').append(start).append(' ');
            process = process.parent().orElse(null);
        }
        String name = ProcessHandle.current().pid() + "-" + System.nanoTime();
        Files.write(to.resolve(name + ".began"), who.toString().getBytes(StandardCharsets.UTF_8));
        Runtime.getRuntime().addShutdownHook(new Thread(() -> write(to, name, root)));
        Set<String> packages = new HashSet<>(Files.readAllLines(to.resolve("packages")));
        try {
            hold(jvm);
        } catch (Exception | LinkageError e) {
            hit(number(UNKNOWN));
            return;
        }
        Ran ran = new Ran(jvm, root, packages);
        jvm.addTransformer(ran, false);
        ran.watchFiles();
    }

    /** Defines the class that has the flags and takes the names of files. */
    private static void hold(Instrumentation jvm) throws IOException, ReflectiveOperationException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream out = new DataOutputStream(bytes);
        out.writeInt(0xcafebabe);
        out.writeInt(52);
        String[] texts = {
            HOLDER, "java/lang/Object", "ran", "[[Z", "seen", "Ljava/util/function/Consumer;"
        };
        out.writeShort(texts.length + 3);
        for (String text : texts) {
            out.writeByte(1);
            out.writeUTF(text);
        }
        for (int name = 1; name <= 2; name++) {
            out.writeByte(7);
            out.writeShort(name);
        }
        // Public, itself and its parent, no interfaces, and two public static fields.
        for (int part : new int[] {0x21, 7, 8, 0, 2, 9, 3, 4, 0, 9, 5, 6, 0, 0, 0}) {
            out.writeShort(part);
        }
        Module base = Object.class.getModule();
        Set<Module> mine = Collections.singleton(Ran.class.getModule());
        Map<String, Set<Module>> opened = Map.of("java.io", mine, "java.lang", mine);
        jvm.redefineModule(
                base, Collections.emptySet(), Map.of(), opened, Collections.emptySet(), Map.of());
        Class<?> holder =
                MethodHandles.privateLookupIn(File.class, MethodHandles.lookup())
                        .defineClass(bytes.toByteArray());
        holder.getField("ran").set(null, RAN);
        Consumer<Object> seen = Ran::seen;
        holder.getField("seen").set(null, seen);
    }

    /** Puts the calls into the JDK. If one of them cannot be, nobody knows what was read. */
    private void watchFiles() {
        Set<String> done = ConcurrentHashMap.newKeySet();
        ClassFileTransformer opens =
                new ClassFileTransformer() {
                    @Override
                    public byte[] transform(
                            ClassLoader loader,
                            String name,
                            Class<?> redefined,
                            ProtectionDomain domain,
                            byte[] bytes) {
                        Map<String, Integer> methods = OPENS.get(name);
                        if (methods == null || loader != null) {
                            return null;
                        }
                        try {
                            ClassFile file = new ClassFile(bytes, "", methods);
                            byte[] changed = file.withCalls();
                            if (file.found == methods.size()) {
                                done.add(name);
                            }
                            return changed;
                        } catch (Throwable e) {
                            return null;
                        }
                    }
                };
        Map<?, ?> reads = reads();
        Set<?> before = new HashSet<>(reads.keySet());
        try {
            jvm.addTransformer(opens, true);
            for (String name : OPENS.keySet()) {
                jvm.retransformClasses(Class.forName(name.replace('/', '.')));
            }
        } catch (Throwable e) {
            done.clear();
        }
        jvm.removeTransformer(opens);
        reads.keySet().retainAll(before);
        if (done.size() < OPENS.size()) {
            hit(number(UNKNOWN));
        }
    }

    /**
     * Which module reads which besides what it declares. The JVM lets a module read all that is
     * in none as soon as an agent changed a class of it. The JDK does not need that here, and a
     * program can ask for it.
     */
    private static Map<?, ?> reads() {
        try {
            Field reads = Class.forName("java.lang.Module$ReflectionData").getDeclaredField("reads");
            reads.setAccessible(true);
            Field map = reads.getType().getDeclaredField("map");
            map.setAccessible(true);
            return (Map<?, ?>) map.get(reads.get(null));
        } catch (ReflectiveOperationException | RuntimeException e) {
            // Another JDK. Whoever asks for it sees a difference.
            return new HashMap<>();
        }
    }

    private static int count() {
        int ran = READ.size();
        synchronized (METHODS) {
            for (int i = 0; i < METHODS.size(); i++) {
                ran += RAN[i >> 12][i & (CHUNK - 1)] ? 1 : 0;
            }
        }
        return ran;
    }

    private static void write(Path to, String name, Path root) {
        // The other hooks run at the same time as this one, and can be the project's.
        try {
            int before = -1;
            for (int i = 0; i < 40 && before != count(); i++) {
                before = count();
                Thread.sleep(50);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        Path part = to.resolve(name + ".part");
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(part))) {
            synchronized (METHODS) {
                for (int i = 0; i < METHODS.size(); i++) {
                    if (RAN[i >> 12][i & (CHUNK - 1)]) {
                        out.println(METHODS.get(i));
                    }
                }
            }
            for (String read : READ.keySet()) {
                if (read.startsWith("class ")) {
                    out.println("\t" + read.substring(6, read.length() - 6) + "\t\t");
                    continue;
                }
                Path path = Paths.get(read).toAbsolutePath().normalize();
                try {
                    // The way there can go through a link.
                    path = path.toRealPath();
                } catch (IOException e) {
                    // It is gone by now.
                }
                if (path.startsWith(root)) {
                    path = root.relativize(path);
                    out.println("read\t" + path.toString().replace('\\', '/'));
                }
            }
            out.println("end");
        } catch (IOException e) {
            return;
        }
        // A name that is there has all of it.
        part.toFile().renameTo(to.resolve(name + ".ran").toFile());
    }

    @Override
    public byte[] transform(
            Module module,
            ClassLoader loader,
            String name,
            Class<?> redefined,
            ProtectionDomain domain,
            byte[] bytes) {
        // What the JDK has is in modules, and what an agent gives to the boot loader is not.
        boolean isBoot = loader == null;
        if (isBoot && (module == null || module.isNamed())
                || name != null && name.startsWith("axiom/record/")) {
            return null;
        }
        String from = placeOf(domain);
        if (from == null) {
            int end = name == null ? -1 : name.lastIndexOf('/');
            if (!packages.contains(end < 0 ? "" : name.substring(0, end))) {
                return null;
            }
            from = "";
        }
        ClassFile file = null;
        try {
            file = new ClassFile(bytes, from, null);
            return file.withCalls();
        } catch (Throwable e) {
            // What is not known to have run counts as run.
            if (file != null) {
                file.allRan();
            } else {
                hit(number(from + "\t" + name + "\t?\t"));
            }
            return null;
        }
    }

    /** Where in the project a class is from, "" for one that does not say, or null. */
    private String placeOf(ProtectionDomain domain) {
        try {
            CodeSource source = domain == null ? null : domain.getCodeSource();
            URL url = source == null ? null : source.getLocation();
            if (url == null) {
                return "";
            }
            // To ask for a path by another kind of address loads all file systems there are,
            // and a test that loads them itself then finds them being loaded.
            if (!url.getProtocol().equals("file")) {
                return url.getProtocol().equals("jrt") ? null : "";
            }
            // Thousands of classes are from one place.
            String known = places.get(url.toString());
            if (known == null) {
                Path path = Paths.get(url.toURI()).toRealPath();
                known = path.startsWith(root)
                        ? "in " + root.relativize(path).toString().replace('\\', '/')
                        : "out";
                places.put(url.toString(), known);
            }
            return known.equals("out") ? null : known.substring(3);
        } catch (Exception | Error e) {
            return "";
        }
    }

    private static int number(String method) {
        synchronized (METHODS) {
            int n = METHODS.size();
            if (RAN[n >> 12] == null) {
                RAN[n >> 12] = new boolean[CHUNK];
            }
            METHODS.add(method);
            return n;
        }
    }

    /** A class file, read once from the front to the back. */
    private static final class ClassFile {
        /** A multiple of four, since a {@code tableswitch} goes by where it is. */
        private static final int ADDED = 12;

        private final byte[] in;
        private final String from;
        /** The only methods to change, with the argument to hand over, or null for all. */
        private final Map<String, Integer> only;
        private final ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        private final DataOutputStream out = new DataOutputStream(bytes);
        private int at;
        private int[] constants;
        private int count;
        private String source = "";
        private String self = "";
        int found;

        ClassFile(byte[] in, String from, Map<String, Integer> only) {
            this.in = in;
            this.from = from;
            this.only = only;
        }

        void allRan() {
            hit(number(from + "\t" + self + "\t" + source + "\t"));
        }

        byte[] withCalls() throws IOException {
            at = 8;
            count = u2(at);
            at += 2;
            constants = new int[count];
            for (int i = 1; i < count; i++) {
                constants[i] = at;
                int tag = in[at];
                at += sizeOf(tag);
                if (tag == 5 || tag == 6) {
                    i++;
                }
            }
            int body = at;
            self = text(u2(constants[u2(at + 2)] + 1));
            at += 6;
            at += 2 + 2 * u2(at);
            skipMembers();
            int methods = at;
            skipMembers();
            for (int left = u2(at), a = at + 2; left > 0; left--, a += 6 + u4(a + 2)) {
                if (text(u2(a)).equals("SourceFile")) {
                    source = text(u2(a + 6));
                }
            }
            int rest = at;

            if (count + 12 > 65535) {
                throw new IOException("no room");
            }
            out.write(in, 0, 8);
            out.writeShort(count + (only == null ? 6 : 12));
            out.write(in, 10, body - 10);
            boolean isJdk = only != null;
            writeName(
                    9, count, HOLDER, isJdk ? "seen" : "ran",
                    isJdk ? "Ljava/util/function/Consumer;" : "[[Z");
            if (isJdk) {
                writeName(
                        11, count + 6, "java/util/function/Consumer", "accept",
                        "(Ljava/lang/Object;)V");
            }
            out.write(in, body, methods - body);
            at = methods;
            writeMethods();
            out.write(in, rest, in.length - rest);
            return bytes.toByteArray();
        }

        /** Six constants for one member of a class, and the last one is what an opcode takes. */
        private void writeName(int kind, int first, String of, String name, String type)
                throws IOException {
            out.writeByte(1);
            out.writeUTF(of);
            out.writeByte(7);
            out.writeShort(first);
            out.writeByte(1);
            out.writeUTF(name);
            out.writeByte(1);
            out.writeUTF(type);
            out.writeByte(12);
            out.writeShort(first + 2);
            out.writeShort(first + 3);
            out.writeByte(kind);
            out.writeShort(first + 1);
            out.writeShort(first + 4);
        }

        private void writeMethods() throws IOException {
            int left = u2(at);
            out.writeShort(left);
            at += 2;
            for (; left > 0; left--) {
                String name = text(u2(at + 2)) + text(u2(at + 4));
                boolean isOne = only == null || only.containsKey(name);
                out.write(in, at, 8);
                int attributes = u2(at + 6);
                at += 8;
                for (; attributes > 0; attributes--) {
                    int size = 6 + u4(at + 2);
                    if (isOne && text(u2(at)).equals("Code")) {
                        found++;
                        writeCode(name);
                    } else {
                        out.write(in, at, size);
                    }
                    at += size;
                }
            }
        }

        private void writeCode(String method) throws IOException {
            int code = at + 14;
            int length = u4(at + 10);
            if (length + ADDED > 65535) {
                throw new IOException("too long");
            }
            int handlers = code + length;
            int attributes = handlers + 2 + 8 * u2(handlers);
            TreeSet<Integer> lines = new TreeSet<>();
            for (int left = u2(attributes), a = attributes + 2; left > 0; left--, a += 6 + u4(a + 2)) {
                if (text(u2(a)).equals("LineNumberTable")) {
                    for (int n = u2(a + 6), line = a + 8; n > 0; n--, line += 4) {
                        lines.add(u2(line + 2));
                    }
                }
            }

            ByteArrayOutputStream buffer = new ByteArrayOutputStream();
            DataOutputStream to = new DataOutputStream(buffer);
            to.writeShort(Math.max(3, u2(at + 6)));
            to.writeShort(u2(at + 8));
            to.writeInt(length + ADDED);
            to.writeByte(0xb2); // getstatic
            to.writeShort(count + 5);
            if (only != null) {
                to.writeByte(0x19); // aload
                to.writeByte(only.get(method));
                to.writeByte(0xb9); // invokeinterface
                to.writeShort(count + 11);
                to.writeShort(0x200);
                to.writeShort(0);
            } else {
                int number = number(from + "\t" + self + "\t" + source + "\t" + ranges(lines));
                to.writeByte(0x11); // sipush
                to.writeShort(number >> 12);
                to.writeByte(0x32); // aaload
                to.writeByte(0x11);
                to.writeShort(number & (CHUNK - 1));
                to.writeByte(0x04); // iconst_1
                to.writeByte(0x54); // bastore
            }
            to.write(in, code, length);
            to.writeShort(u2(handlers));
            for (int a = handlers + 2; a < attributes; a += 8) {
                to.writeShort(u2(a) + ADDED);
                to.writeShort(u2(a + 2) + ADDED);
                to.writeShort(u2(a + 4) + ADDED);
                to.writeShort(u2(a + 6));
            }
            int kept = 0;
            ByteArrayOutputStream tables = new ByteArrayOutputStream();
            DataOutputStream table = new DataOutputStream(tables);
            for (int left = u2(attributes), a = attributes + 2; left > 0; left--) {
                int size = 6 + u4(a + 2);
                String name = text(u2(a));
                // Where types are annotated is said by places in the code, and only to tools.
                if (!name.endsWith("TypeAnnotations")) {
                    kept++;
                    writeTable(table, name, a, size);
                }
                a += size;
            }
            to.writeShort(kept);
            to.write(tables.toByteArray());
            out.writeShort(u2(at));
            out.writeInt(buffer.size());
            out.write(buffer.toByteArray());
        }

        /** As in {@code 3-5,9}. A method without lines stands for all of its file. */
        private static String ranges(TreeSet<Integer> lines) {
            StringBuilder all = new StringBuilder();
            int last = -1;
            for (int line : lines) {
                if (line == last + 1 && last > 0) {
                    int dash = all.lastIndexOf("-");
                    if (dash > all.lastIndexOf(",")) {
                        all.setLength(dash);
                    }
                    all.append('-').append(line);
                } else {
                    all.append(all.length() == 0 ? "" : ",").append(line);
                }
                last = line;
            }
            return all.toString();
        }

        private void writeTable(DataOutputStream to, String name, int a, int size)
                throws IOException {
            int each = name.equals("LineNumberTable") ? 4 : name.startsWith("LocalVariableT") ? 10 : 0;
            if (each > 0) {
                to.write(in, a, 8);
                for (int n = u2(a + 6), one = a + 8; n > 0; n--, one += each) {
                    to.writeShort(u2(one) + ADDED);
                    to.write(in, one + 2, each - 2);
                }
            } else if (name.equals("StackMapTable")) {
                byte[] frames = frames(a + 6);
                to.writeShort(u2(a));
                to.writeInt(frames.length);
                to.write(frames);
            } else {
                to.write(in, a, size);
            }
        }

        /** The first frame is further on, and so is each {@code new} that one speaks of. */
        private byte[] frames(int a) throws IOException {
            ByteArrayOutputStream buffer = new ByteArrayOutputStream();
            DataOutputStream to = new DataOutputStream(buffer);
            int left = u2(a);
            to.writeShort(left);
            a += 2;
            int add = ADDED;
            for (; left > 0; left--, add = 0) {
                int type = in[a++] & 0xff;
                if (type < 64) {
                    if (type + add < 64) {
                        to.writeByte(type + add);
                    } else {
                        to.writeByte(251);
                        to.writeShort(type + add);
                    }
                } else if (type < 128) {
                    if (type + add < 128) {
                        to.writeByte(type + add);
                    } else {
                        to.writeByte(247);
                        to.writeShort(type - 64 + add);
                    }
                    a = types(to, a, 1);
                } else {
                    to.writeByte(type);
                    to.writeShort(u2(a) + add);
                    a += 2;
                    if (type == 247) {
                        a = types(to, a, 1);
                    } else if (type > 251 && type < 255) {
                        a = types(to, a, type - 251);
                    } else if (type == 255) {
                        for (int list = 0; list < 2; list++) {
                            int n = u2(a);
                            to.writeShort(n);
                            a = types(to, a + 2, n);
                        }
                    }
                }
            }
            return buffer.toByteArray();
        }

        private int types(DataOutputStream to, int a, int n) throws IOException {
            for (; n > 0; n--) {
                int tag = in[a++];
                to.writeByte(tag);
                if (tag == 7 || tag == 8) {
                    to.writeShort(u2(a) + (tag == 8 ? ADDED : 0));
                    a += 2;
                }
            }
            return a;
        }

        private void skipMembers() {
            int left = u2(at);
            at += 2;
            for (; left > 0; left--) {
                int attributes = u2(at + 6);
                at += 8;
                for (; attributes > 0; attributes--) {
                    at += 6 + u4(at + 2);
                }
            }
        }

        private int sizeOf(int tag) throws IOException {
            switch (tag) {
                case 1:
                    return 3 + u2(at + 1);
                case 7:
                case 8:
                case 16:
                case 19:
                case 20:
                    return 3;
                case 15:
                    return 4;
                case 3:
                case 4:
                case 9:
                case 10:
                case 11:
                case 12:
                case 17:
                case 18:
                    return 5;
                case 5:
                case 6:
                    return 9;
                default:
                    throw new IOException("a constant of an unknown kind");
            }
        }

        private String text(int constant) {
            int a = constants[constant];
            return new String(in, a + 3, u2(a + 1), StandardCharsets.UTF_8);
        }

        private int u2(int a) {
            return (in[a] & 0xff) << 8 | in[a + 1] & 0xff;
        }

        private int u4(int a) {
            return u2(a) << 16 | u2(a + 2);
        }
    }
}
