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
import java.util.TreeMap;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicLong;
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
import net.minecraft.util.RandomSource;
import net.minecraft.world.Difficulty;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.Pose;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.monster.RangedAttackMob;
import net.minecraft.world.entity.projectile.arrow.AbstractArrow;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.level.ClipContext;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.ServerExplosion;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.SlabBlock;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.SlabType;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.level.storage.ServerLevelData;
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

    record Plunge(String name, String kind, boolean small, int burning, int frozen, String helmet, double x, double height, String blocks, int ticks) {
        TreeMap<String, List<int[]>> cells() {
            TreeMap<String, List<int[]>> found = new TreeMap<>();
            for (String part : blocks.isEmpty() ? new String[0] : blocks.split(";")) {
                String[] words = part.split(" ");
                int[] side = new int[6];
                for (int rank = 0; rank < 6; rank++) side[rank] = Integer.parseInt(words[rank + 1]);
                for (int x = side[0]; x <= side[3]; x++) for (int y = side[1]; y <= side[4]; y++) for (int z = side[2]; z <= side[5]; z++)
                    found.computeIfAbsent(words[0], key -> new ArrayList<>()).add(new int[] {x, y, z});
            }
            return found;
        }
    }

    static final String BANK = "powder_snow -2 64 -2 2 65 2";
    static final String PATCH = "powder_snow 0 64 0 0 64 0";
    static final Plunge[] PLUNGES = {
        new Plunge("vache", "cow", false, 0, 0, null, 0.5, 64.0, BANK, 260),
        new Plunge("cochon", "pig", false, 0, 0, null, 0.5, 64.0, BANK, 170),
        new Plunge("mouton", "sheep", false, 0, 0, null, 0.5, 64.0, BANK, 170),
        new Plunge("poule", "chicken", false, 0, 0, null, 0.5, 64.0, BANK, 310),
        new Plunge("veau", "cow", true, 0, 0, null, 0.5, 64.0, BANK, 170),
        new Plunge("zombie", "zombie", false, 0, 0, null, 0.5, 64.0, BANK, 210),
        new Plunge("petit zombie", "zombie", true, 0, 0, null, 0.5, 64.0, BANK, 170),
        new Plunge("araignee", "spider", false, 0, 0, null, 0.5, 64.0, BANK, 210),
        new Plunge("creeper", "creeper", false, 0, 0, null, 0.5, 64.0, BANK, 210),
        new Plunge("squelette", "skeleton", false, 0, 0, null, 0.5, 64.0, BANK, 200),
        new Plunge("squelette deja gele", "skeleton", false, 0, 60, null, 0.5, 64.0, BANK, 60),
        new Plunge("zombie casque de cuir", "zombie", false, 0, 0, "leather_helmet", 0.5, 64.0, BANK, 170),
        new Plunge("zombie casque de cuir deja gele", "zombie", false, 0, 60, "leather_helmet", 0.5, 64.0, BANK, 60),
        new Plunge("zombie casque de fer", "zombie", false, 0, 0, "iron_helmet", 0.5, 64.0, BANK, 170),
        new Plunge("zombie en feu", "zombie", false, 100, 0, null, 0.5, 64.0, BANK, 40),
        new Plunge("vache en feu", "cow", false, 100, 0, null, 0.5, 64.0, BANK, 40),
        new Plunge("vache en feu dans la neige au deuxieme bloc", "cow", false, 100, 0, null, 0.5, 66.5, BANK, 60),
        new Plunge("araignee en feu a cheval sur quatre blocs", "spider", false, 100, 0, null, 1.0, 64.0, "powder_snow 0 64 0 1 64 1", 40),
        new Plunge("vache gelee en feu hors de la neige", "cow", false, 100, 100, null, 0.5, 64.0, "", 60),
        new Plunge("vache gelee dans le feu", "cow", false, 0, 100, null, 0.5, 64.0, "fire 0 64 0 0 64 0", 40),
        new Plunge("vache gelee entre neige et feu", "cow", false, 0, 100, null, 1.0, 64.0, "powder_snow 0 64 0 0 64 0;fire 1 64 0 1 64 0", 40),
        new Plunge("vache entre feu et neige", "cow", false, 0, 0, null, 1.0, 64.0, "fire 0 64 0 0 64 0;powder_snow 1 64 0 1 64 0", 40),
        new Plunge("vache gelee dans la lave", "cow", false, 0, 100, null, 0.5, 64.0, "lava 0 64 0 0 64 0", 12),
        new Plunge("vache gelee dans l'eau", "cow", false, 0, 100, null, 0.5, 64.0, "water -2 64 -2 2 64 2", 60),
        new Plunge("vache d'un bloc", "cow", false, 0, 0, null, 0.5, 65.0, BANK, 40),
        new Plunge("vache de deux blocs et demi", "cow", false, 0, 0, null, 0.5, 68.4, BANK, 40),
        new Plunge("vache de trois blocs", "cow", false, 0, 0, null, 0.5, 69.0, BANK, 40),
        new Plunge("creeper de six blocs", "creeper", false, 0, 0, null, 0.5, 72.0, BANK, 40),
        new Plunge("vache qui traverse la neige", "cow", false, 0, 0, null, 0.5, 71.0, "powder_snow -2 68 -2 2 69 2", 80),
        new Plunge("vache au bord", "cow", false, 0, 0, null, 0.5, 64.0, PATCH, 320),
        new Plunge("zombie au bord", "zombie", false, 0, 0, null, 0.5, 64.0, PATCH, 320),
        new Plunge("araignee au bord", "spider", false, 0, 0, null, 0.5, 64.0, PATCH, 320),
        new Plunge("poule au bord", "chicken", false, 0, 0, null, 0.5, 64.0, PATCH, 320),
        new Plunge("creeper au bord", "creeper", false, 0, 0, null, 0.5, 64.0, PATCH, 320),
    };
    static final int YARD = 14;
    static final int SKY = 72;

    static String state(RandomSource source) throws Exception {
        return Long.toHexString(((AtomicLong) hidden(source, LegacyRandomSource.class, "seed")).get());
    }

    static void furnish(Plunge plunge) {
        for (int x = -YARD; x <= YARD; x++) for (int y = FLOOR; y < FLOOR + 8; y++) for (int z = -YARD; z <= YARD; z++) fill(x, y, z, "air");
        plunge.cells().forEach((name, cells) -> cells.forEach(at -> fill(at[0], at[1], at[2], name)));
    }

    static String gone(Plunge plunge) {
        StringJoiner gone = new StringJoiner(" ");
        plunge.cells().forEach((name, cells) -> cells.forEach(at -> {
            BlockPos cell = new BlockPos(at[0], at[1], at[2]);
            if (level.getBlockState(cell).isAir()) gone.add(at[0] + " " + at[1] + " " + at[2]);
        }));
        return gone.toString();
    }

    static String lit(LightLayer layer, int top, int usual) {
        TreeMap<Integer, StringJoiner> levels = new TreeMap<>();
        for (int x = -YARD; x <= YARD; x++) for (int y = FLOOR; y < top; y++) for (int z = -YARD; z <= YARD; z++) {
            int light = level.getBrightness(layer, new BlockPos(x, y, z));
            if (light != usual) levels.computeIfAbsent(light, key -> new StringJoiner(" ")).add(x + " " + y + " " + z);
        }
        StringJoiner out = new StringJoiner(",", "{", "}");
        levels.forEach((light, cells) -> out.add("\"" + light + "\":\"" + cells + "\""));
        return out.toString();
    }

    static String cells(Plunge plunge) {
        StringJoiner kinds = new StringJoiner(",", "{", "}");
        plunge.cells().forEach((name, cells) -> {
            StringJoiner listed = new StringJoiner(" ");
            cells.forEach(at -> listed.add(at[0] + " " + at[1] + " " + at[2]));
            kinds.add("\"" + name + "\":\"" + listed + "\"");
        });
        return kinds.toString();
    }

    static String words(Object... parts) {
        StringJoiner words = new StringJoiner(" ");
        for (Object part : parts) words.add(String.valueOf(part));
        return words.toString();
    }

    static String route(Mob one) {
        net.minecraft.world.level.pathfinder.Path route = one.getNavigation().getPath();
        if (route == null) return "null";
        StringJoiner nodes = new StringJoiner(" ");
        nodes.add((route.canReach() ? "+" : "-") + route.getNextNodeIndex());
        for (int rank = 0; rank < route.getNodeCount(); rank++) {
            BlockPos node = route.getNodePos(rank);
            nodes.add(node.getX() + "," + node.getY() + "," + node.getZ());
        }
        return nodes.toString();
    }

    static String changes(String[] before, String[] row, String route) {
        StringJoiner shown = new StringJoiner(" ");
        for (int rank = 0; rank < row.length; rank++) shown.add(rank < before.length && before[rank].equals(row[rank]) ? "." : row[rank]);
        return shown.add(route).toString().replaceAll("( \\.)+$", "");
    }

    static String plunged(Plunge plunge, int rank, long seed) throws Exception {
        Mob one = creature(plunge.kind());
        one.setId(1000000 + rank);
        one.snapTo(plunge.x(), plunge.height(), 0.5, 0.0f, 0.0f);
        one.setYHeadRot(0.0f);
        one.setYBodyRot(0.0f);
        one.setOnGround(plunge.height() == FLOOR);
        if (plunge.small()) one.setBaby(true);
        if (plunge.helmet() != null) one.setItemSlot(EquipmentSlot.HEAD, new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:" + plunge.helmet()))));
        one.setRemainingFireTicks(plunge.burning());
        one.setTicksFrozen(plunge.frozen());
        one.getRandom().setSeed(seed);
        level.getRandom().setSeed(~seed);
        String shade = lit(LightLayer.SKY, SKY, 15);
        String glow = lit(LightLayer.BLOCK, FLOOR + 2, 0);
        List<String> rows = new ArrayList<>();
        String[] before = {};
        String trail = "";
        for (int now = 0; now < plunge.ticks() && !one.isRemoved(); now++) {
            advance();
            one.checkDespawn();
            one.setOldPosAndRot();
            one.tickCount++;
            one.tick();
            Vec3 speed = one.getDeltaMovement();
            String touching = (one.onGround() ? "1" : "0") + (one.horizontalCollision ? "1" : "0") + (one.isInWater() ? "1" : "0");
            String[] row = words(one.getX(), one.getY(), one.getZ(), speed.x, speed.y, speed.z, one.getYRot(), one.getXRot(), one.yHeadRot, one.yBodyRot, touching, one.fallDistance,
                state(one.getRandom()), one.xxa, one.zza, one.getSpeed(), one.getHealth(), one.getRemainingFireTicks(), state(level.getRandom()), one.getNoActionTime(), "?", "?",
                one.getTicksFrozen(), one.getAttributeValue(Attributes.MOVEMENT_SPEED)).split(" ");
            String route = route(one);
            rows.add("\"" + changes(before, row, route.equals(trail) ? "." : route) + "\"");
            before = row;
            trail = route;
        }
        StringJoiner permanent = new StringJoiner(" ");
        one.getAttribute(Attributes.MOVEMENT_SPEED).getModifiers().forEach(given -> permanent.add(given.id() + " " + given.amount() + " " + given.operation() + " " + one.getAttribute(Attributes.MOVEMENT_SPEED).getPermanentModifiers().contains(given)));
        int age = one instanceof AgeableMob && plunge.small() ? -24000 : 0;
        String line = "{\"name\":\"" + plunge.name() + "\",\"kind\":\"" + plunge.kind() + "\",\"id\":" + rank + ",\"pos\":\"" + plunge.x() + " " + plunge.height() + " 0.5\",\"yaw\":0,\"on_ground\":" + (plunge.height() == FLOOR)
            + ",\"seed\":" + seed + ",\"level_seed\":" + ~seed + ",\"small\":" + (plunge.small() && age == 0) + ",\"age\":" + age + ",\"love\":0,\"egg\":6000,\"burning\":" + plunge.burning()
            + ",\"frozen\":" + plunge.frozen() + ",\"helmet\":" + (plunge.helmet() == null ? "null" : "\"" + plunge.helmet() + "\"") + ",\"held\":null,\"floor\":\"stone\",\"blocks\":" + cells(plunge)
            + ",\"difficulty\":\"normal\",\"hour\":18000,\"darkness\":" + level.getSkyDarken() + ",\"sky\":" + shade + ",\"glow\":" + glow + ",\"players\":[],\"others\":[],\"hits\":[],\"turns\":null,\"gone\":\"" + gone(plunge) + "\",\"permanent\":\"" + permanent + "\",\"ticks\":[" + String.join(",", rows) + "]}";
        one.discard();
        return line;
    }

    static void frost(Path out) throws Exception {
        List<String> lives = new ArrayList<>();
        Random seeds = new Random(28);
        on(() -> {
            server.tickRateManager().setFrozen(true);
            server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), "time set 18000");
            return null;
        });
        for (Plunge plunge : PLUNGES) {
            on(() -> {
                furnish(plunge);
                return null;
            });
            Thread.sleep(700);
            long seed = seeds.nextLong() >>> 16;
            lives.add(on(() -> plunged(plunge, lives.size(), seed)));
        }
        Files.writeString(out, "{\"columns\":[\"x\",\"y\",\"z\",\"vx\",\"vy\",\"vz\",\"lacet\",\"tangage\",\"tete\",\"corps\",\"sol/collision/eau\",\"chute\",\"graine_creature\",\"entree_droite\",\"entree_avant\",\"vitesse\",\"sante\",\"feu\",\"graine_niveau\",\"inactivite\",\"objectifs\",\"etat\",\"gel\",\"allure\",\"chemin\"],\"lives\":[\n"
            + String.join(",\n", lives) + "\n]}\n");
    }

    static final String[] SPEARS = {"wooden_spear", "stone_spear", "copper_spear", "iron_spear", "golden_spear", "diamond_spear", "netherite_spear"};
    static final double[] PACES = {0.0, 0.1, 0.22, 0.24, 0.26, 0.3, 0.6};

    static void advance() {
        ServerLevelData clock = (ServerLevelData) level.getLevelData();
        clock.setGameTime(clock.getGameTime() + 1);
    }

    static ItemStack spear(String name) {
        ItemStack spear = new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:" + name)));
        player.setItemSlot(EquipmentSlot.MAINHAND, spear);
        return player.getMainHandItem();
    }

    static String charge(Random dice, Mob one, String name, int steady, int restart, int ticks) {
        spear(name);
        player.stopUsingItem();
        List<String> rows = new ArrayList<>();
        for (int now = 0; now < ticks; now++) {
            advance();
            if (now == 0 || now == restart) {
                player.stopUsingItem();
                player.startUsingItem(InteractionHand.MAIN_HAND);
            }
            double pace = PACES[steady >= 0 ? steady : dice.nextInt(PACES.length)];
            boolean near = steady >= 0 || dice.nextInt(6) != 0;
            player.snapTo(0.5, FLOOR, 0.5, 0.0f, 0.0f);
            player.setYHeadRot(0.0f);
            player.setKnownMovement(new Vec3(0.0, 0.0, pace));
            one.snapTo(near ? 0.5 : 6.5, FLOOR + 0.5, 3.5, 0.0f, 0.0f);
            one.setDeltaMovement(Vec3.ZERO);
            one.setHealth(one.getMaxHealth());
            one.damageCooldownTime = 0;
            boolean known = player.wasRecentlyStabbed(one, 10);
            player.doTick();
            float hurt = one.getMaxHealth() - one.getHealth();
            boolean pushed = one.getDeltaMovement().lengthSqr() > 0.0;
            rows.add("\"" + player.getTicksUsingItem() + " " + pace + " " + (near ? 1 : 0) + " " + (known ? 1 : 0) + " " + hurt + " " + (pushed ? 1 : 0) + " " + (player.wasRecentlyStabbed(one, 10) ? 1 : 0) + "\"");
        }
        return "{\"item\":\"" + name + "\",\"restart\":" + restart + ",\"ticks\":[" + String.join(",", rows) + "]}";
    }

    static String pierced(Random dice, Mob one, int parts, ItemStack spear) {
        player.stopUsingItem();
        player.startUsingItem(InteractionHand.MAIN_HAND);
        float yaw = parts == 0 || dice.nextInt(4) == 0 ? dice.nextFloat() * 360.0f - 180.0f : 45.0f * (dice.nextInt(8) - 4);
        float pitch = parts == 0 || dice.nextInt(4) == 0 ? dice.nextFloat() * 180.0f - 90.0f : 45.0f * (dice.nextInt(5) - 2);
        Vec3 feet = place(dice, parts);
        player.snapTo(feet.x, feet.y, feet.z, yaw, pitch);
        player.setYHeadRot(yaw);
        Vec3 eye = player.getEyePosition(), gaze = player.getViewVector(1.0f);
        player.setKnownMovement(gaze.scale(0.4));
        Vec3 mark = eye.add(gaze.scale(1.0 + dice.nextDouble() * 4.5)).add(dice.nextDouble() - 0.5, -0.7 + (dice.nextDouble() - 0.5) * 1.4, dice.nextDouble() - 0.5);
        one.snapTo(mark.x, mark.y, mark.z, 0.0f, 0.0f);
        one.setDeltaMovement(Vec3.ZERO);
        one.setHealth(one.getMaxHealth());
        one.damageCooldownTime = 0;
        spear.setDamageValue(0);
        spear.onUseTick(level, player, spear.getUseDuration(player) - 20);
        return "[\"" + at(feet) + "\"," + yaw + "," + pitch + ",\"" + at(player.getKnownMovement()) + "\",\"" + at(mark) + "\"," + (player.wasRecentlyStabbed(one, 10) ? 1 : 0) + "]";
    }

    static void charges(Path out, int count) throws Exception {
        clear();
        Mob one = creature("cow");
        one.setNoAi(true);
        one.getAttribute(Attributes.MAX_HEALTH).setBaseValue(1000.0);
        level.addFreshEntity(one);
        Random dice = new Random(29);
        List<String> charges = new ArrayList<>(), thrusts = new ArrayList<>();
        for (int rank = 0; rank < PACES.length; rank++) charges.add(charge(dice, one, "iron_spear", rank, -1, 40));
        for (String name : SPEARS) charges.add(charge(dice, one, name, -1, 60, 120));
        String cells = terrain(dice);
        ItemStack spear = spear("iron_spear");
        int[] grids = {1, 2, 16, 0};
        for (int rank = 0; rank < count; rank++) {
            advance();
            thrusts.add(pierced(dice, one, grids[rank % 8 == 7 ? 3 : rank % 3], spear));
        }
        one.discard();
        Files.writeString(out, "{\"charges\":[\n" + String.join(",\n", charges) + "\n],\"cells\":" + cells + ",\n\"thrusts\":[\n" + String.join(",\n", thrusts) + "\n]}\n");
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
                if (!args[1].equals("gel")) player = visitor();
                switch (args[1]) {
                    case "rayons" -> rays(Path.of(args[0]), Integer.parseInt(args[2]));
                    case "postures" -> postures(Path.of(args[0]), Integer.parseInt(args[2]));
                    case "charge" -> charges(Path.of(args[0]), Integer.parseInt(args[2]));
                    case "gel" -> {
                    }
                    default -> throw new IllegalArgumentException(args[1]);
                }
                return null;
            });
            if (args[1].equals("gel")) frost(Path.of(args[0]));
        } catch (Exception error) {
            error.printStackTrace();
        }
        Runtime.getRuntime().halt(0);
    }
}
