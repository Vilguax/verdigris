import java.io.PrintWriter;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import java.util.zip.CRC32;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.RandomSource;
import net.minecraft.world.level.LevelReader;
import net.minecraft.world.level.ScheduledTickAccess;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

public class ShapeProbe {
    static final Map<BlockPos, BlockState> WORLD = new HashMap<>();
    static final TreeSet<String> ASKED = new TreeSet<>();

    static Object answer(Object proxy, Method method, Object[] args) throws Throwable {
        BlockState air = Block.BLOCK_STATE_REGISTRY.byId(0);
        switch (method.getName()) {
            case "getBlockState": return WORLD.getOrDefault((BlockPos) args[0], air);
            case "getFluidState": return WORLD.getOrDefault((BlockPos) args[0], air).getFluidState();
            case "getHeight": if (args == null) return 384; break;
            case "getMinY": return -64;
            case "getRawBrightness", "getBrightness": return 0;
            case "scheduleTick": return null;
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

    static Object stand(Class<?> type) {
        return Proxy.newProxyInstance(ShapeProbe.class.getClassLoader(), new Class<?>[]{type}, ShapeProbe::answer);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        TagLoader.loadTagsForExistingRegistries(
                new MultiPackResourceManager(PackType.SERVER_DATA,
                        List.of(ServerPacksSource.createVanillaPackSource().fullResources())),
                RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY)).forEach(tags -> tags.apply());
        LevelReader level = (LevelReader) stand(LevelReader.class);
        ScheduledTickAccess ticks = (ScheduledTickAccess) stand(ScheduledTickAccess.class);
        RandomSource random = RandomSource.create(0);
        BlockPos origin = new BlockPos(0, 64, 0);
        List<String> cases = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(args[0]))) {
            if (line.isBlank()) continue;
            String[] words = line.trim().split(" ");
            BlockState state = Block.BLOCK_STATE_REGISTRY.byId(Integer.parseInt(words[0]));
            Direction from = Direction.values()[Integer.parseInt(words[1])];
            WORLD.clear();
            WORLD.put(origin, state);
            StringBuilder base = new StringBuilder();
            for (int i = 2; i < words.length; i++) {
                String[] pair = words[i].split("=");
                Direction side = Direction.values()[Integer.parseInt(pair[0])];
                WORLD.put(origin.relative(side), Block.BLOCK_STATE_REGISTRY.byId(Integer.parseInt(pair[1])));
                base.append(i > 2 ? "," : "").append("[").append(pair[0]).append(",").append(pair[1]).append("]");
            }
            BlockPos at = origin.relative(from);
            CRC32 crc = new CRC32();
            int changed = 0;
            for (int id = 0; id < Block.BLOCK_STATE_REGISTRY.size(); id++) {
                BlockState neighbour = Block.BLOCK_STATE_REGISTRY.byId(id);
                WORLD.put(at, neighbour);
                BlockState after = state.updateShape(level, ticks, origin, from, at, neighbour, random);
                int found = Block.BLOCK_STATE_REGISTRY.getId(after);
                crc.update(found & 255);
                crc.update(found >> 8);
                if (after != state) changed++;
            }
            cases.add("[" + words[0] + "," + words[1] + ",[" + base + "]," + changed + "," + crc.getValue() + "]");
        }
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Path.of(args[1]), StandardCharsets.UTF_8))) {
            out.print("[\n" + String.join(",\n", cases) + "]\n");
        }
        System.out.println("cas: " + cases.size() + ", appels sans reponse: " + ASKED);
    }
}
