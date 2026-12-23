import com.mojang.authlib.GameProfile;
import io.netty.channel.ChannelFutureListener;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Random;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.resources.Identifier;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.level.ClipContext;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.BlockHitResult;
import net.minecraft.world.phys.HitResult;
import net.minecraft.world.phys.Vec3;

public class SenseProbe {
    static final int SIDE = 12;
    static final int FLOOR = 64;
    static final String[] SEERS = {"zombie", "skeleton", "spider", "creeper", "cow", "chicken"};
    static final String[] SHAPES = {"stone", "stone", "oak_slab", "oak_stairs", "oak_fence", "cobblestone_wall", "glass_pane", "oak_trapdoor", "chest", "cactus", "snow", "lantern", "oak_door", "powder_snow", "hopper", "end_rod"};
    static ServerLevel level;
    static MinecraftServer server;
    static ServerPlayer player;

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
                if (value instanceof MinecraftServer found) return found;
            }
        }
        return null;
    }

    static ServerPlayer visitor() {
        GameProfile profile = new GameProfile(new UUID(0, 7), "Sonde");
        ServerPlayer one = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
        Connection link = new Connection(PacketFlow.SERVERBOUND) {
            @Override
            public void send(Packet<?> packet, ChannelFutureListener listener, boolean flush) {
            }
        };
        new ServerGamePacketListenerImpl(server, link, one, CommonListenerCookie.createInitial(profile, false));
        one.snapTo(0.5, FLOOR, 0.5, 0.0f, 0.0f);
        level.addNewPlayer(one);
        one.setGameMode(GameType.SURVIVAL);
        return one;
    }

    static Mob creature(String kind) {
        Mob one = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse("minecraft:" + kind)).create(level, EntitySpawnReason.COMMAND);
        one.setYHeadRot(0.0f);
        one.setYBodyRot(0.0f);
        return one;
    }

    static String at(Vec3 where) {
        return where.x + " " + where.y + " " + where.z;
    }

    static String clipped(Vec3 from, Vec3 to) {
        BlockHitResult hit = level.clip(new ClipContext(from, to, ClipContext.Block.COLLIDER, ClipContext.Fluid.NONE, player));
        return hit.getType() == HitResult.Type.MISS ? "" : at(hit.getLocation());
    }

    static String terrain(Random dice) {
        StringJoiner cells = new StringJoiner(",", "[", "]");
        for (int x = 0; x < SIDE; x++) for (int y = 0; y < SIDE; y++) for (int z = 0; z < SIDE; z++) {
            BlockState state = Block.BLOCK_STATE_REGISTRY.byId(0);
            if (dice.nextInt(10) == 0) {
                Block block = BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:" + SHAPES[dice.nextInt(SHAPES.length)]));
                List<BlockState> forms = block.getStateDefinition().getPossibleStates();
                state = forms.get(dice.nextInt(forms.size()));
                cells.add("[" + x + "," + (FLOOR + y) + "," + z + "," + Block.BLOCK_STATE_REGISTRY.getId(state) + "]");
            }
            level.setBlock(new BlockPos(x, FLOOR + y, z), state, 2 | 16 | 32 | 512);
        }
        return cells.toString();
    }

    static double side(Random dice, int parts) {
        if (parts == 0) return -1.0 + dice.nextDouble() * (SIDE + 2);
        return -1.0 + dice.nextInt((SIDE + 2) * parts + 1) / (double) parts;
    }

    static Vec3 place(Random dice, int parts) {
        return new Vec3(side(dice, parts), FLOOR + side(dice, parts), side(dice, parts));
    }

    static void rays(Path out, int count) throws Exception {
        Random dice = new Random(26);
        String cells = terrain(dice);
        int[] grids = {1, 2, 16, 0};
        List<String> looks = new ArrayList<>(), rays = new ArrayList<>(), shares = new ArrayList<>();
        for (int rank = 0; rank < count; rank++) {
            int parts = grids[rank % 8 == 7 ? 3 : rank % 3];
            Mob seer = creature(SEERS[dice.nextInt(SEERS.length)]);
            seer.setPos(place(dice, parts));
            player.setPos(place(dice, parts));
            player.setPose(dice.nextInt(3) == 0 ? Pose.CROUCHING : Pose.STANDING);
            Vec3 from = seer.getEyePosition(), to = player.getEyePosition();
            looks.add("[\"" + at(from) + "\",\"" + at(to) + "\"," + (seer.hasLineOfSight(player) ? 1 : 0) + ",\"" + clipped(from, to) + "\"]");
        }
        for (int rank = 0; rank < count; rank++) {
            int parts = grids[rank % 8 == 7 ? 3 : rank % 3];
            Vec3 from = place(dice, parts), to = place(dice, parts);
            rays.add("[\"" + at(from) + "\",\"" + at(to) + "\",\"" + clipped(from, to) + "\"]");
        }
        for (int rank = 0; rank < count / 10; rank++) {
            int parts = grids[rank % 8 == 7 ? 3 : rank % 3];
            Mob one = creature(SEERS[dice.nextInt(SEERS.length)]);
            one.setPos(place(dice, parts));
            Vec3 center = place(dice, parts);
            AABB box = one.getBoundingBox();
            shares.add("[\"" + at(center) + "\",\"" + at(box.getMinPosition()) + "\",\"" + at(box.getMaxPosition()) + "\",\"" + ServerExplosion.getSeenPercent(center, one) + "\"]");
        }
        List<String> limits = new ArrayList<>();
        for (double length : new double[] {0.0, 127.9, 128.0, Math.nextUp(128.0), 128.1}) {
            Mob seer = creature("zombie"), other = creature("zombie");
            seer.setPos(-64.0, FLOOR + 40, 0.5);
            other.setPos(-64.0 + length, FLOOR + 40, 0.5);
            limits.add("[\"" + at(seer.getEyePosition()) + "\",\"" + at(other.getEyePosition()) + "\"," + (seer.hasLineOfSight(other) ? 1 : 0) + "]");
        }
        Files.writeString(out, "{\"cells\":" + cells + ",\n\"looks\":[\n" + String.join(",\n", looks) + "\n],\"rays\":[\n" + String.join(",\n", rays)
            + "\n],\"shares\":[\n" + String.join(",\n", shares) + "\n],\"limits\":[\n" + String.join(",\n", limits) + "\n]}\n");
    }

    static <T> T on(java.util.concurrent.Callable<T> work) throws Exception {
        AtomicReference<T> found = new AtomicReference<>();
        AtomicReference<Exception> lost = new AtomicReference<>();
        server.executeBlocking(() -> {
            try {
                found.set(work.call());
            } catch (Exception error) {
                lost.set(error);
            }
        });
        if (lost.get() != null) throw lost.get();
        return found.get();
    }

    public static void main(String[] args) throws Exception {
        Locale.setDefault(Locale.ROOT);
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false",
            "level-type=minecraft\\:flat", "max-tick-time=-1", "generate-structures=false", "pause-when-empty-seconds=0", "spawn-monsters=false",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:air\",\"height\"\\:127},{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:1}],\"biome\"\\:\"minecraft\\:the_void\"}", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        server = running();
        while (server == null || !server.isReady()) {
            Thread.sleep(200);
            server = running();
        }
        level = server.overworld();
        try {
            on(() -> {
                for (int x = -9; x <= 9; x++) for (int z = -3; z <= 3; z++) level.setChunkForced(x, z, true);
                for (int x = -9; x <= 9; x++) for (int z = -3; z <= 3; z++) level.getChunk(x, z);
                player = visitor();
                switch (args[1]) {
                    case "rayons" -> rays(Path.of(args[0]), Integer.parseInt(args[2]));
                    default -> throw new IllegalArgumentException(args[1]);
                }
                return null;
            });
        } catch (Exception error) {
            error.printStackTrace();
        }
        Runtime.getRuntime().halt(0);
    }
}
