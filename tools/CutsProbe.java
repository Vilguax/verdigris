import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.StringJoiner;
import java.util.TreeSet;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.shapes.VoxelShape;

public class CutsProbe {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Path.of(args[0]), StandardCharsets.UTF_8))) {
            out.print("{\"game_version\":\"26.3\",\"cuts\":" + cuts() + "}\n");
        }
    }

    static String cuts() {
        Set<List<AABB>> seen = new HashSet<>();
        StringJoiner out = new StringJoiner(",", "[", "]");
        int count = Block.BLOCK_STATE_REGISTRY.size();
        for (int id = 0; id < count; id++) {
            BlockState state = Block.BLOCK_STATE_REGISTRY.byId(id);
            VoxelShape shape = state.getCollisionShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO);
            List<AABB> boxes = shape.toAabbs();
            if (boxes.isEmpty() || !seen.add(boxes)) {
                continue;
            }
            StringJoiner axes = new StringJoiner(",", "[" + id + ",[", "]]");
            boolean finer = false;
            for (Direction.Axis axis : Direction.Axis.values()) {
                TreeSet<Double> sides = new TreeSet<>();
                boxes.forEach(box -> {
                    sides.add(box.min(axis) + 0.0);
                    sides.add(box.max(axis) + 0.0);
                });
                TreeSet<Double> grid = new TreeSet<>();
                shape.getCoords(axis).forEach((double cut) -> grid.add(cut + 0.0));
                finer |= !grid.equals(sides);
                axes.add(grid.toString().replace(" ", ""));
            }
            if (finer) {
                out.add(axes.toString());
            }
        }
        return out.toString();
    }
}
