import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.StringJoiner;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.attributes.AttributeModifier;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.pathfinder.Node;

public class PathProbe {
    static final int QUIET = 2 | 16;
    static final double BONUS = 0.11485;
    static final String[] BARRIERS = {"oak_fence", "nether_brick_fence", "cobblestone_wall", "oak_fence_gate", "oak_door", "iron_door", "stone_brick_wall"};
    static final String[] BLOCKS = {"stone", "stone_slab", "oak_stairs", "oak_fence", "cobblestone_wall", "oak_fence_gate", "oak_door", "white_carpet",
        "oak_trapdoor", "water", "short_grass", "snow", "cactus", "soul_sand", "honey_block", "farmland", "rail", "glass_pane", "chest", "magma_block"};
    static final String[] KINDS = {"cow", "pig", "sheep", "chicken", "chicken", "zombie", "creeper", "spider"};

    static ServerLevel level;
    static boolean far;
    static int span = 4;
    static int away = 6;

    static Object hidden(Object owner, Class<?> type, String name) throws Exception {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }

    static MinecraftServer running() throws Exception {
        for (Thread thread : Thread.getAllStackTraces().keySet()) {
            if (!thread.getName().equals("Server thread")) continue;
            Object holder = hidden(thread, Thread.class, "holder");
            Object task = hidden(holder, holder.getClass(), "task");
            if (task == null) continue;
            for (Field field : task.getClass().getDeclaredFields()) {
                field.setAccessible(true);
                Object value = field.get(task);
                if (value instanceof AtomicReference<?> reference) value = reference.get();
                if (value instanceof MinecraftServer server) return server;
            }
        }
        return null;
    }

    static BlockState pick(Random random, String[] names) {
        Block block = BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:" + names[random.nextInt(names.length)]));
        List<BlockState> states = block.getStateDefinition().getPossibleStates();
        return states.get(random.nextInt(states.size()));
    }

    static String nameOf(BlockState state) {
        return state.toString().replace("Block{minecraft:", "").replace("}", "");
    }

    static String join(String between, int... numbers) {
        StringJoiner words = new StringJoiner(between);
        for (int number : numbers) words.add(Integer.toString(number));
        return words.toString();
    }

    static String at(BlockPos pos, String between) {
        return join(between, pos.getX(), pos.getY(), pos.getZ());
    }

    static Map<BlockPos, BlockState> scatter(Random random, int cx, int cz) {
        Map<BlockPos, BlockState> cells = new LinkedHashMap<>();
        double density = 0.05 + random.nextDouble() * 0.3;
        for (int x = cx - span; x <= cx + span; x++) {
            for (int z = cz - span; z <= cz + span; z++) {
                if (random.nextDouble() > density || (x == cx && z == cz)) continue;
                BlockState state = pick(random, BLOCKS);
                boolean near = Math.abs(x - cx) <= 1 && Math.abs(z - cz) <= 1;
                if (!near || state.getFluidState().isEmpty()) cells.put(new BlockPos(x, 64, z), state);
            }
        }
        cells.put(new BlockPos(cx, 64, cz), pick(random, BARRIERS));
        return cells;
    }

    static String blocks(Map<BlockPos, BlockState> cells) {
        Map<String, StringJoiner> groups = new LinkedHashMap<>();
        for (BlockPos pos : cells.keySet()) {
            String name = nameOf(level.getBlockState(pos));
            groups.computeIfAbsent(name, key -> new StringJoiner(" ")).add(at(pos, " "));
        }
        StringJoiner out = new StringJoiner(",", "{", "}");
        groups.forEach((name, places) -> out.add("\"" + name + "\":\"" + places + "\""));
        return out.toString();
    }

    static String found(net.minecraft.world.level.pathfinder.Path path) {
        if (path == null) return "null";
        StringJoiner nodes = new StringJoiner(",", "[", "]");
        for (int index = 0; index < path.getNodeCount(); index++) {
            Node node = path.getNode(index);
            nodes.add("\"" + join(" ", node.x, node.y, node.z) + " " + node.type.name().toLowerCase() + " " + node.costMalus + " " + node.g + " " + node.h + "\"");
        }
        return "{\"reached\":" + path.canReach() + ",\"goal\":[" + at(path.getTarget(), ",") + "],\"nodes\":" + nodes + "}";
    }

    static String search(Random random) {
        int cx = random.nextInt(9) - 4;
        int cz = random.nextInt(9) - 4;
        Map<BlockPos, BlockState> cells = scatter(random, cx, cz);
        cells.forEach((pos, state) -> level.setBlock(pos, state, QUIET));
        String kind = KINDS[random.nextInt(KINDS.length)];
        Mob mob = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse("minecraft:" + kind)).create(level, EntitySpawnReason.COMMAND);
        boolean centered = random.nextInt(3) == 0;
        double x = cx + (centered ? 0.5 : 0.05 + random.nextDouble() * 0.9);
        double z = cz + (centered ? 0.5 : 0.05 + random.nextDouble() * 0.9);
        boolean doors = random.nextInt(6) == 0;
        mob.setPos(x, 64.0, z);
        mob.setOnGround(true);
        mob.getNavigation().setCanOpenDoors(doors);
        double bonus = far ? BONUS * (random.nextDouble() - random.nextDouble()) : 0;
        if (far) mob.getAttribute(Attributes.FOLLOW_RANGE).addPermanentModifier(
            new AttributeModifier(Identifier.parse("minecraft:random_spawn_bonus"), bonus, AttributeModifier.Operation.ADD_MULTIPLIED_BASE));
        BlockPos target = new BlockPos(cx + random.nextInt(2 * away + 1) - away, 63 + random.nextInt(3), cz + random.nextInt(2 * away + 1) - away);
        int reach = random.nextInt(3);
        String found = found(mob.getNavigation().createPath(target, reach));
        String line = "{\"kind\":\"" + kind + "\",\"pos\":\"" + x + " 64.0 " + z + "\",\"on_ground\":true,\"floats\":null,\"doors\":" + doors
            + (far ? ",\"bonus\":\"" + bonus + "\"" : "") + ",\"target\":[" + at(target, ",") + "],\"reach\":" + reach + ",\"blocks\":" + blocks(cells) + ",\"found\":" + found + "}";
        mob.discard();
        cells.keySet().forEach(pos -> level.setBlock(pos, Blocks.AIR.defaultBlockState(), QUIET));
        return line;
    }

    static void record(Path out, int count, long seed) {
        Random random = new Random(seed);
        StringJoiner lines = new StringJoiner(",\n", "{\"paths\":[\n", "\n]}\n");
        for (int index = 0; index < count; index++) lines.add(search(random));
        try (PrintWriter writer = new PrintWriter(Files.newBufferedWriter(out, StandardCharsets.UTF_8))) {
            writer.print(lines);
        } catch (java.io.IOException error) {
            throw new java.io.UncheckedIOException(error);
        }
    }

    public static void main(String[] args) throws Exception {
        far = args.length > 3 && args[3].equals("loin");
        if (far) {
            span = 10;
            away = 24;
        }
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false",
            "level-type=minecraft\\:flat", "max-tick-time=-1", "generate-structures=false",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:air\",\"height\"\\:127},{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:1}],\"biome\"\\:\"minecraft\\:the_void\"}", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        MinecraftServer server = running();
        while (server == null || !server.isReady()) {
            Thread.sleep(200);
            server = running();
        }
        ServerLevel overworld = server.overworld();
        level = overworld;
        server.executeBlocking(() -> {
            for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) level.setChunkForced(x, z, true);
            for (int x = -3; x <= 3; x++) for (int z = -3; z <= 3; z++) level.getChunk(x, z);
            record(Path.of(args[0]), Integer.parseInt(args[1]), Long.parseLong(args[2]));
        });
        Runtime.getRuntime().halt(0);
    }
}
