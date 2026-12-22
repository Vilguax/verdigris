import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.StringJoiner;
import java.util.function.Function;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.AABB;

public class CollisionProbe {
    static final EmptyBlockGetter LEVEL = EmptyBlockGetter.INSTANCE;

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Path.of(args[0]), StandardCharsets.UTF_8))) {
            out.print("{\"game_version\":\"26.3\"");
            table(out, "shapes", CollisionProbe::boxes);
            table(out, "friction", s -> Float.toString(s.getBlock().getFriction()));
            table(out, "speed_factor", s -> Float.toString(s.getBlock().getSpeedFactor()));
            table(out, "fluids", s -> s.getFluidState().isEmpty() ? "null"
                    : "[\"" + BuiltInRegistries.FLUID.getKey(s.getFluidState().getType()).getPath().replace("flowing_", "")
                            + "\"," + s.getFluidState().getAmount() + "]");
            out.print("}");
        }
    }

    static String boxes(BlockState state) {
        StringJoiner joined = new StringJoiner(",", "[", "]");
        for (AABB b : state.getCollisionShape(LEVEL, BlockPos.ZERO).toAabbs()) {
            joined.add("[" + b.minX + "," + b.minY + "," + b.minZ + "," + b.maxX + "," + b.maxY + "," + b.maxZ + "]");
        }
        return joined.toString();
    }

    static void table(PrintWriter out, String name, Function<BlockState, String> read) {
        Map<String, Integer> values = new LinkedHashMap<>();
        StringJoiner runs = new StringJoiner(",", "[", "]");
        int previous = -1;
        int length = 0;
        int count = Block.BLOCK_STATE_REGISTRY.size();
        for (int id = 0; id < count; id++) {
            String value = read.apply(Block.BLOCK_STATE_REGISTRY.byId(id));
            int next = values.size();
            int index = values.computeIfAbsent(value, key -> next);
            if (index != previous && length > 0) {
                runs.add(previous + "," + length);
                length = 0;
            }
            previous = index;
            length++;
        }
        runs.add(previous + "," + length);
        out.print(",\"" + name + "\":{\"values\":[" + String.join(",", values.keySet()) + "],\"runs\":" + runs + "}");
    }
}
