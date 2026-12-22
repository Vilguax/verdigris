import java.io.PrintWriter;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import java.util.zip.CRC32;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.LevelReader;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

public class SurvivalProbe {
    static final int[][] SLOTS = {
            {0, 0, 0}, {0, -1, 0}, {0, 1, 0},
            {0, 0, -1}, {0, 0, 1}, {-1, 0, 0}, {1, 0, 0},
            {0, -1, -1}, {0, -1, 1}, {-1, -1, 0}, {1, -1, 0}};
    static final Map<BlockPos, BlockState> WORLD = new HashMap<>();
    static final TreeSet<String> ASKED = new TreeSet<>();

    static Object answer(Object proxy, java.lang.reflect.Method method, Object[] args) throws Throwable {
        BlockState air = Block.BLOCK_STATE_REGISTRY.byId(0);
        switch (method.getName()) {
            case "getBlockState": return WORLD.getOrDefault((BlockPos) args[0], air);
            case "getFluidState": return WORLD.getOrDefault((BlockPos) args[0], air).getFluidState();
            case "getHeight": if (args == null) return 384; break;
            case "getMinY": return -64;
            case "getRawBrightness", "getBrightness": return 0;
            default:
        }
        if (method.isDefault()) return InvocationHandler.invokeDefault(proxy, method, args);
        ASKED.add(method.getName());
        Class<?> type = method.getReturnType();
        if (type == boolean.class) return false;
        if (type == int.class) return 0;
        if (type == float.class) return 0f;
        if (type == long.class) return 0L;
        if (type == double.class) return 0d;
        return null;
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        TagLoader.loadTagsForExistingRegistries(
                new MultiPackResourceManager(PackType.SERVER_DATA,
                        List.of(ServerPacksSource.createVanillaPackSource().fullResources())),
                RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY)).forEach(tags -> tags.apply());
        LevelReader level = (LevelReader) Proxy.newProxyInstance(
                SurvivalProbe.class.getClassLoader(), new Class<?>[]{LevelReader.class}, SurvivalProbe::answer);
        int n = Block.BLOCK_STATE_REGISTRY.size();
        BlockPos origin = new BlockPos(0, 64, 0);
        Map<String, Integer> sets = new LinkedHashMap<>();
        List<String> cases = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            if (line.isBlank()) continue;
            String[] words = line.trim().split(" ");
            BlockState plant = Block.BLOCK_STATE_REGISTRY.byId(Integer.parseInt(words[0]));
            WORLD.clear();
            StringBuilder base = new StringBuilder();
            for (int i = 1; i < words.length; i++) {
                String[] pair = words[i].split("=");
                int[] d = SLOTS[Integer.parseInt(pair[0])];
                WORLD.put(origin.offset(d[0], d[1], d[2]), Block.BLOCK_STATE_REGISTRY.byId(Integer.parseInt(pair[1])));
                base.append(i > 1 ? "," : "").append("[").append(pair[0]).append(",").append(pair[1]).append("]");
            }
            StringBuilder found = new StringBuilder();
            for (int slot = 0; slot < SLOTS.length; slot++) {
                BlockPos at = origin.offset(SLOTS[slot][0], SLOTS[slot][1], SLOTS[slot][2]);
                BlockState kept = WORLD.get(at);
                CRC32 crc = new CRC32();
                int kinds = 0;
                for (int id = 0; id < n; id++) {
                    WORLD.put(at, Block.BLOCK_STATE_REGISTRY.byId(id));
                    boolean ok = plant.canSurvive(level, origin);
                    crc.update(ok ? 1 : 0);
                    if (ok) kinds++;
                }
                if (kept == null) WORLD.remove(at);
                else WORLD.put(at, kept);
                String set = kinds + "," + crc.getValue();
                sets.putIfAbsent(set, sets.size());
                found.append(slot > 0 ? "," : "").append(sets.get(set));
            }
            cases.add("[" + words[0] + ",[" + base + "],[" + found + "]]");
        }
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Path.of(args[1]), StandardCharsets.UTF_8))) {
            out.print("{\"slots\":[");
            for (int i = 0; i < SLOTS.length; i++) {
                out.print((i > 0 ? "," : "") + "[" + SLOTS[i][0] + "," + SLOTS[i][1] + "," + SLOTS[i][2] + "]");
            }
            out.print("],\n\"sets\":[\n");
            int i = 0;
            for (String s : sets.keySet()) out.print((i++ > 0 ? ",\n" : "") + "[" + s + "]");
            out.print("],\n\"cases\":[\n" + String.join(",\n", cases) + "]}\n");
        }
        System.out.println("cas: " + cases.size() + ", ensembles: " + sets.size() + ", appels sans reponse: " + ASKED);
    }
}
