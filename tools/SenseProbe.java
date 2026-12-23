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
import net.minecraft.world.Difficulty;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.monster.RangedAttackMob;
import net.minecraft.world.entity.projectile.arrow.AbstractArrow;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.ClipContext;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.SlabType;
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

    static String box(AABB box) {
        return at(box.getMinPosition()) + "\",\"" + at(box.getMaxPosition());
    }

    static String aimed(Mob archer, int count) {
        double[] sum = new double[3];
        for (int rank = 0; rank < count; rank++) {
            ((RangedAttackMob) archer).performRangedAttack(player, 1.0f);
            List<AbstractArrow> flying = level.getEntitiesOfClass(AbstractArrow.class, archer.getBoundingBox().inflate(4.0));
            if (flying.size() != 1) throw new IllegalStateException(flying.size() + " fleches");
            Vec3 speed = flying.get(0).getDeltaMovement();
            sum[0] += speed.x / count;
            sum[1] += speed.y / count;
            sum[2] += speed.z / count;
            flying.get(0).discard();
        }
        return sum[0] + " " + sum[1] + " " + sum[2];
    }

    static void fill(int x, int y, int z, String name) {
        level.setBlock(new BlockPos(x, y, z), BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:" + name)).defaultBlockState(), 2 | 16);
    }

    static void clear() {
        for (int x = -6; x <= 6; x++) for (int y = FLOOR; y < FLOOR + 6; y++) for (int z = -6; z <= 6; z++) fill(x, y, z, "air");
    }

    static void flood(int depth) {
        for (int x = -2; x <= 2; x++) for (int y = 0; y < 4; y++) for (int z = -2; z <= 2; z++) fill(x, FLOOR + y, z, y < depth ? "water" : "air");
    }

    static String stance(String name) {
        clear();
        player.setShiftKeyDown(false);
        player.setSprinting(false);
        player.getAbilities().flying = false;
        player.stopFallFlying();
        player.setItemSlot(EquipmentSlot.CHEST, ItemStack.EMPTY);
        player.setPose(Pose.STANDING);
        for (int tick = 0; tick < 3; tick++) {
            player.snapTo(0.5, FLOOR, 0.5, 0.0f, 0.0f);
            player.doTick();
        }
        player.snapTo(0.5, FLOOR, 0.5, 0.0f, 0.0f);
        String[] words = name.split(" ");
        for (String word : words) switch (word) {
            case "accroupi" -> player.setShiftKeyDown(true);
            case "vol" -> player.getAbilities().flying = true;
            case "sprint" -> player.setSprinting(true);
            case "eau" -> flood(4);
            case "mare" -> flood(1);
            case "bassin" -> flood(2);
            case "dalle" -> {
                BlockState slab = BuiltInRegistries.BLOCK.getValue(Identifier.parse("minecraft:oak_slab")).defaultBlockState().setValue(SlabBlock.TYPE, SlabType.TOP);
                for (int x = -1; x <= 1; x++) for (int z = -1; z <= 1; z++) level.setBlock(new BlockPos(x, FLOOR + 1, z), slab, 2 | 16);
            }
            case "plafond" -> {
                for (int x = -1; x <= 1; x++) for (int z = -1; z <= 1; z++) fill(x, FLOOR + 1, z, "stone");
            }
            case "elytres" -> {
                player.setItemSlot(EquipmentSlot.CHEST, new ItemStack(Items.ELYTRA));
                player.setPos(0.5, FLOOR + 30, 0.5);
                player.setOnGround(false);
                player.startFallFlying();
            }
            default -> {
            }
        }
        List<String> poses = new ArrayList<>();
        for (int tick = 0; tick < 4; tick++) {
            if (tick == 2 && words[0].equals("baisse")) flood(1);
            if (tick == 2 && words[0].equals("vide")) flood(0);
            if (tick == 2 && words[0].equals("ralentit")) player.setSprinting(false);
            player.doTick();
            if (words[0].equals("baisse") || words[0].equals("vide") || words[0].equals("ralentit")) player.snapTo(0.5, FLOOR, 0.5, 0.0f, 0.0f);
            if (words[0].equals("elytres")) player.setPos(0.5, FLOOR + 30, 0.5);
            poses.add(player.getPose().name().toLowerCase(Locale.ROOT));
        }
        Mob zombie = creature("zombie");
        String line = "[\"" + name + "\",\"" + String.join(" ", poses) + "\"," + player.getBbHeight() + "," + player.getEyeHeight() + "," + player.getVisibilityPercent(level, zombie) + "]";
        clear();
        return line;
    }

    static void postures(Path out, int count) throws Exception {
        List<String> boxes = new ArrayList<>(), blows = new ArrayList<>(), shots = new ArrayList<>(), stances = new ArrayList<>();
        server.setDifficulty(Difficulty.HARD, true);
        Random dice = new Random(27);
        for (Pose pose : new Pose[] {Pose.STANDING, Pose.CROUCHING, Pose.SWIMMING, Pose.FALL_FLYING}) {
            String name = pose.name().toLowerCase(Locale.ROOT);
            player.snapTo(5.3, FLOOR, 0.7, 0.0f, 0.0f);
            player.setPose(pose);
            boxes.add("[\"" + name + "\",\"" + at(player.position()) + "\",\"" + box(player.getBoundingBox()) + "\",\"" + player.getEyePosition().y + "\"]");
            double height = player.getBbHeight();
            for (String kind : new String[] {"zombie", "skeleton", "spider", "creeper"}) {
                Mob one = creature(kind);
                double wide = (one.getBbWidth() + player.getBbWidth()) / 2.0;
                double[] lifts = {0.0, height - 0.01, height + 0.01, 1.55, 1.7, 0.01 - one.getBbHeight(), -0.01 - one.getBbHeight()};
                for (double lift : lifts) for (double gap : new double[] {0.2, 0.8, 0.82, 0.83, 0.84, 1.0}) {
                    one.setPos(player.getX() + wide + gap, FLOOR + lift, player.getZ() + dice.nextDouble() * 0.5);
                    blows.add("[\"" + kind + "\",\"" + name + "\",\"" + at(one.position()) + "\"," + (one.isWithinMeleeAttackRange(player) ? 1 : 0) + "]");
                }
            }
            for (double away : new double[] {4.0, 8.0, 14.0}) {
                Mob archer = creature("skeleton");
                archer.setItemSlot(EquipmentSlot.MAINHAND, new ItemStack(Items.BOW));
                archer.setPos(5.3 - away, FLOOR, 1.9);
                shots.add("[\"" + name + "\",\"" + at(archer.getEyePosition()) + "\",\"" + aimed(archer, count) + "\"]");
            }
        }
        for (String name : new String[] {"debout", "accroupi", "sprint", "eau", "eau sprint", "eau accroupi", "eau sprint accroupi", "mare sprint", "bassin sprint", "baisse eau sprint", "vide eau sprint", "ralentit eau sprint", "vol accroupi", "vol eau sprint", "dalle", "dalle accroupi", "plafond", "elytres", "elytres accroupi"}) stances.add(stance(name));
        Files.writeString(out, "{\"boxes\":[\n" + String.join(",\n", boxes) + "\n],\"blows\":[\n" + String.join(",\n", blows) + "\n],\"shots\":[\n" + String.join(",\n", shots)
            + "\n],\"stances\":[\n" + String.join(",\n", stances) + "\n]}\n");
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
                    case "postures" -> postures(Path.of(args[0]), Integer.parseInt(args[2]));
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
