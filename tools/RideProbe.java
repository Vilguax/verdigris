import com.mojang.authlib.GameProfile;
import io.netty.channel.ChannelFutureListener;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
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
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.AgeableMob;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.control.MoveControl;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.goal.WrappedGoal;
import net.minecraft.world.entity.ai.navigation.PathNavigation;
import net.minecraft.world.entity.animal.chicken.Chicken;
import net.minecraft.world.entity.monster.zombie.Zombie;
import net.minecraft.world.entity.projectile.arrow.AbstractArrow;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.storage.ServerLevelData;
import net.minecraft.world.phys.Vec3;

public class RideProbe {
    static final int FIRST_ID = 1000000;
    static final long EPOCH = 100000;
    static final int WIDE = 20;
    static final String[] COLUMNS = {"x", "y", "z", "vx", "vy", "vz", "lacet", "tangage", "tete", "corps", "sol/collision/eau", "chute", "graine_creature", "entree_droite", "entree_avant", "vitesse", "sante", "feu", "graine_niveau", "inactivite",
        "objectifs", "etat", "age", "oeuf", "cible", "agressif", "monture", "tire", "chemin"};
    static ServerLevel level;
    static MinecraftServer server;
    static ServerPlayer player;

    record Beast(String kind, double x, double y, double z, float yaw, boolean small, int age, int mount, long seed, int parity, String held, float health) {
        static Beast of(String kind, double x, double y, double z) { return new Beast(kind, x, y, z, 0.0f, false, 0, -1, 0, 0, null, 0.0f); }
        Beast yaw(float to) { return new Beast(kind, x, y, z, to, small, age, mount, seed, parity, held, health); }
        Beast little() { return new Beast(kind, x, y, z, yaw, true, age, mount, seed, parity, held, health); }
        Beast aged(int to) { return new Beast(kind, x, y, z, yaw, small, to, mount, seed, parity, held, health); }
        Beast on(int slot) { return new Beast(kind, x, y, z, yaw, small, age, slot, seed, parity, held, health); }
        Beast seeded(long to, int id) { return new Beast(kind, x, y, z, yaw, small, age, mount, to, id, held, health); }
        Beast held(String item) { return new Beast(kind, x, y, z, yaw, small, age, mount, seed, parity, item, health); }
        Beast at(float health) { return new Beast(kind, x, y, z, yaw, small, age, mount, seed, parity, held, health); }
    }

    record Hit(int tick, int slot, float amount, boolean byPlayer) {}

    record Swap(int tick, int slot, String held) {}

    record Ride(String name, String difficulty, int hour, int ticks, double[] from, double[] by, String mode, List<String> blocks, List<Beast> herd, List<Hit> hits, boolean later, List<Swap> swaps) {
        Ride(String name, String difficulty, int hour, int ticks, double[] from, double[] by, String mode, List<String> blocks, List<Beast> herd, List<Hit> hits) { this(name, difficulty, hour, ticks, from, by, mode, blocks, herd, hits, false, List.of()); }
        Ride boardedLater() { return new Ride(name, difficulty, hour, ticks, from, by, mode, blocks, herd, hits, true, swaps); }
        Ride swapping(Swap... more) { return new Ride(name, difficulty, hour, ticks, from, by, mode, blocks, herd, hits, later, List.of(more)); }
    }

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
            @Override public void send(Packet<?> packet, ChannelFutureListener listener, boolean flush) {}
        };
        new ServerGamePacketListenerImpl(server, link, one, CommonListenerCookie.createInitial(profile, false));
        one.snapTo(0.5, 64.0, 10.5, 0.0f, 0.0f);
        level.addNewPlayer(one);
        one.setGameMode(GameType.SURVIVAL);
        one.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        return one;
    }

    static void order(String text) { server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text); }

    static <T> T on(java.util.concurrent.Callable<T> work) throws Exception {
        AtomicReference<T> found = new AtomicReference<>();
        AtomicReference<Throwable> wrong = new AtomicReference<>();
        server.executeBlocking(() -> { try { found.set(work.call()); } catch (Throwable error) { wrong.set(error); } });
        if (wrong.get() != null) throw new IllegalStateException(wrong.get());
        return found.get();
    }

    static void clear() {
        List<Entity> all = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (!(one instanceof ServerPlayer)) all.add(one);
        all.forEach(Entity::discard);
    }

    static String seed(Entity one) throws Exception { return Long.toHexString(((AtomicLong) hidden(one.getRandom(), one.getRandom().getClass(), "seed")).get()); }

    static String levelSeed() throws Exception {
        Object source = level.getRandom();
        return Long.toHexString(((AtomicLong) hidden(source, source.getClass(), "seed")).get());
    }

    static void ranks(StringJoiner told, String mark, GoalSelector goals) {
        int rank = 0;
        for (WrappedGoal goal : goals.getAvailableGoals()) { if (goal.isRunning()) told.add(mark + rank); rank++; }
    }

    static String slot(List<Mob> herd, Entity one) { return one == null ? "-" : one == player ? "J0" : String.valueOf(herd.indexOf(one)); }

    static String[] row(Mob one, List<Mob> herd) throws Exception {
        MoveControl<?> control = (MoveControl<?>) hidden(one, Mob.class, "moveControl");
        PathNavigation nav = (PathNavigation) hidden(one, Mob.class, "navigation");
        Object stride = hidden(control, MoveControl.class, "operation");
        var path = nav.getPath();
        StringJoiner active = new StringJoiner(",").setEmptyValue("-");
        ranks(active, "c", (GoalSelector) hidden(one, Mob.class, "targetSelector"));
        ranks(active, "o", (GoalSelector) hidden(one, Mob.class, "goalSelector"));
        String route = "null";
        if (path != null) {
            StringJoiner nodes = new StringJoiner(" ");
            for (int rank = 0; rank < path.getNodeCount(); rank++) { BlockPos at = path.getNodePos(rank); nodes.add(at.getX() + "," + at.getY() + "," + at.getZ()); }
            route = (path.canReach() ? "+" : "-") + path.getNextNodeIndex() + " " + nodes;
        }
        Vec3 at = one.position(), by = one.getDeltaMovement();
        return new String[] {
            "" + at.x, "" + at.y, "" + at.z, "" + by.x, "" + by.y, "" + by.z, "" + one.getYRot(), "" + one.getXRot(), "" + one.yHeadRot, "" + one.yBodyRot,
            (one.onGround() ? "1" : "0") + (one.horizontalCollision ? "1" : "0") + (one.isInWater() ? "1" : "0"), "" + one.fallDistance, seed(one), "" + one.xxa, "" + one.zza, "" + one.getSpeed(),
            "" + one.getHealth(), "" + one.getRemainingFireTicks(), levelSeed(), "" + one.getNoActionTime(), active.toString(),
            switch (stride.toString()) { case "WAIT" -> "attente"; case "MOVE_TO" -> "aller"; case "JUMPING" -> "saut"; case "STRAFE" -> "cote"; default -> stride.toString(); },
            "" + (one instanceof AgeableMob aged ? aged.getAge() : 0), "" + (one instanceof Chicken bird ? bird.eggTime : 0), slot(herd, one.getTarget()), one.isAggressive() ? "1" : "0", slot(herd, one.getVehicle()), one.isUsingItem() ? "" + one.getTicksUsingItem() : "-", route};
    }

    static String shorten(String[] now, String[] before) {
        StringBuilder line = new StringBuilder();
        int last = now.length - 1;
        int end = now[last].equals(before[last]) ? last : now.length;
        while (end > 0 && end <= last && now[end - 1].equals(before[end - 1])) end--;
        for (int rank = 0; rank < end; rank++) {
            if (rank > 0) line.append(' ');
            if (rank == last) {
                String[] fresh = now[last].split(" ", 2), old = before[last].split(" ", 2);
                line.append(fresh.length == 2 && old.length == 2 && fresh[1].equals(old[1]) ? fresh[0] : now[last]);
            } else line.append(now[rank].equals(before[rank]) ? "." : now[rank]);
        }
        return line.toString();
    }

    static void build(List<String> blocks) {
        for (String one : blocks) {
            String[] words = one.split(" ");
            order("fill " + String.join(" ", List.of(words).subList(1, words.length)) + " minecraft:" + words[0]);
        }
    }

    static void raze() {
        order("fill -" + WIDE + " 56 -" + WIDE + " " + WIDE + " 63 " + WIDE + " minecraft:stone");
        for (int y = 64; y < 80; y += 8) order("fill -" + WIDE + " " + y + " -" + WIDE + " " + WIDE + " " + (y + 7) + " " + WIDE + " minecraft:air");
    }

    static String gathered(Map<String, StringJoiner> groups) {
        StringJoiner told = new StringJoiner(",", "{", "}");
        groups.forEach((key, cells) -> told.add("\"" + key + "\":\"" + cells + "\""));
        return told.toString();
    }

    static String name(BlockState state) {
        String text = state.toString().replaceFirst("^Block\\{minecraft:", "").replaceFirst("}", "");
        return text;
    }

    static String stage() {
        Map<String, StringJoiner> blocks = new TreeMap<>(), sky = new TreeMap<>(), glow = new TreeMap<>();
        for (int x = -WIDE; x <= WIDE; x++) for (int y = 57; y < 80; y++) for (int z = -WIDE; z <= WIDE; z++) {
            BlockPos at = new BlockPos(x, y, z);
            String cell = x + " " + y + " " + z;
            BlockState state = level.getBlockState(at);
            String usual = y <= 63 ? "stone" : "air";
            boolean near = false;
            if (y < 63) for (BlockPos by : BlockPos.betweenClosed(at.offset(-1, -1, -1), at.offset(1, 1, 1))) near |= by.getY() <= 63 && !name(level.getBlockState(by)).equals("stone");
            if (!name(state).equals(usual) || near) blocks.computeIfAbsent(name(state), key -> new StringJoiner(" ")).add(cell);
            int light = level.getBrightness(LightLayer.SKY, at), lamp = level.getBrightness(LightLayer.BLOCK, at);
            if (y > 62 && light != (y > 63 ? 15 : 0)) sky.computeIfAbsent("" + light, key -> new StringJoiner(" ")).add(cell);
            if (y > 62 && lamp > 0) glow.computeIfAbsent("" + lamp, key -> new StringJoiner(" ")).add(cell);
        }
        return "\"blocks\":" + gathered(blocks) + ",\"darkness\":" + level.getSkyDarken() + ",\"sky\":" + gathered(sky) + ",\"glow\":" + gathered(glow);
    }

    static void visit(Entity one) {
        if (one.isRemoved()) return;
        one.checkDespawn();
        if (one.isRemoved()) return;
        Entity mount = one.getVehicle();
        if (mount != null) {
            if (!mount.isRemoved() && mount.hasPassenger(one)) return;
            one.stopRiding();
        }
        level.tickNonPassenger(one);
    }

    static String told(Beast one) {
        return "{\"kind\":\"" + one.kind() + "\",\"pos\":\"" + one.x() + " " + one.y() + " " + one.z() + "\",\"yaw\":" + one.yaw() + ",\"small\":" + one.small() + ",\"age\":" + one.age() + ",\"on\":" + (one.mount() < 0 ? "null" : one.mount())
            + ",\"seed\":" + one.seed() + ",\"id\":" + one.parity() + ",\"held\":" + (one.held() == null ? "null" : "\"" + one.held() + "\"") + ",\"health\":" + (one.health() == 0.0f ? "null" : one.health()) + "}";
    }

    static ItemStack held(String item) { return new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:" + item))); }

    static String live(Ride ride) throws Exception {
        on(() -> { clear(); raze(); order("difficulty " + ride.difficulty()); order("time set " + ride.hour()); build(ride.blocks()); player.snapTo(ride.from()[0], ride.from()[1], ride.from()[2], 0.0f, 0.0f); player.setGameMode(GameType.byName(ride.mode())); return null; });
        Thread.sleep(700);
        return on(() -> {
            level.updateSkyBrightness();
            String scenery = stage();
            List<Mob> herd = new ArrayList<>();
            int rank = 0;
            for (Beast beast : ride.herd()) {
                Mob one = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse("minecraft:" + beast.kind())).create(level, EntitySpawnReason.COMMAND);
                one.setId(FIRST_ID + beast.parity());
                one.snapTo(beast.x(), beast.y(), beast.z(), beast.yaw(), 0.0f);
                one.yHeadRot = beast.yaw();
                one.yBodyRot = beast.yaw();
                if (one instanceof Zombie zombie && beast.small()) zombie.setBaby(true);
                if (one instanceof AgeableMob aged) aged.setAge(beast.age());
                if (one instanceof Chicken bird) bird.eggTime = 9000;
                if (beast.held() != null) one.setItemSlot(EquipmentSlot.MAINHAND, held(beast.held()));
                if (beast.health() > 0.0f) one.setHealth(beast.health());
                herd.add(one);
                level.addFreshEntity(one);
                if (beast.mount() >= 0 && !ride.later()) {
                    Mob mount = herd.get(beast.mount());
                    if (mount instanceof Chicken bird) bird.setChickenJockey(true);
                    if (!one.startRiding(mount, true, false)) throw new IllegalStateException("refus");
                }
                rank++;
            }
            for (int slot = 0; slot < herd.size(); slot++) herd.get(slot).getRandom().setSeed(ride.herd().get(slot).seed());
            level.getRandom().setSeed(ride.name().hashCode());
            List<String[]> before = new ArrayList<>();
            List<StringJoiner> rows = new ArrayList<>();
            for (int slot = 0; slot < herd.size(); slot++) { before.add(new String[COLUMNS.length]); java.util.Arrays.fill(before.get(slot), ""); rows.add(new StringJoiner(",", "[", "]")); }
            int[] left = new int[herd.size()];
            int boarded = 0, strolled = 0;
            StringJoiner shots = new StringJoiner(",", "[", "]"), swaps = new StringJoiner(",", "[", "]");
            for (Swap swap : ride.swaps()) swaps.add("[" + swap.tick() + "," + swap.slot() + ",\"" + swap.held() + "\"]");
            for (int now = 1; now <= ride.ticks(); now++) {
                ((ServerLevelData) level.getLevelData()).setGameTime(EPOCH + now);
                player.snapTo(ride.from()[0] + ride.by()[0] * now, ride.from()[1] + ride.by()[1] * now, ride.from()[2] + ride.by()[2] * now, 0.0f, 0.0f);
                player.setHealth(20.0f);
                player.damageCooldownTime = 0;
                for (Hit hit : ride.hits()) if (hit.tick() == now) herd.get(hit.slot()).hurtServer(level, hit.byPlayer() ? level.damageSources().playerAttack(player) : level.damageSources().generic(), hit.amount());
                if (ride.later() && boarded == 0) {
                    strolled = herd.get(0).getNavigation().isInProgress() ? strolled + 1 : 0;
                    if (strolled == 6) { boarded = now; ((Chicken) herd.get(0)).setChickenJockey(true); if (!herd.get(1).startRiding(herd.get(0), false, false)) throw new IllegalStateException("refus"); }
                }
                for (Swap swap : ride.swaps()) if (swap.tick() == now) herd.get(swap.slot()).setItemSlot(EquipmentSlot.MAINHAND, held(swap.held()));
                for (Mob one : herd) visit(one);
                List<Entity> flying = new ArrayList<>();
                for (Entity one : level.getAllEntities()) if (one instanceof AbstractArrow) flying.add(one);
                for (Entity one : flying) { shots.add("[" + now + ",\"" + one.getX() + " " + one.getY() + " " + one.getZ() + "\"]"); one.discard(); }
                for (int slot = 0; slot < herd.size(); slot++) {
                    if (left[slot] > 0) continue;
                    if (herd.get(slot).isRemoved()) { left[slot] = now; continue; }
                    String[] fresh = row(herd.get(slot), herd);
                    rows.get(slot).add("\"" + shorten(fresh, before.get(slot)) + "\"");
                    before.set(slot, fresh);
                }
            }
            StringJoiner beasts = new StringJoiner(",", "[", "]"), hits = new StringJoiner(",", "[", "]"), ticks = new StringJoiner(",\n", "[", "]");
            for (Beast beast : ride.herd()) beasts.add(told(beast));
            for (Hit hit : ride.hits()) hits.add("[" + hit.tick() + "," + hit.slot() + "," + hit.amount() + "," + hit.byPlayer() + "]");
            for (StringJoiner one : rows) ticks.add(one.toString());
            double[] from = ride.from(), by = ride.by();
            System.err.println("VIE " + ride.name() + " partis " + java.util.Arrays.toString(left) + " " + level.getRandom().getClass().getSimpleName() + " " + herd.get(0).getRandom().getClass().getSimpleName());
            clear();
            return "{\"name\":\"" + ride.name() + "\",\"difficulty\":\"" + ride.difficulty() + "\",\"hour\":" + ride.hour() + ",\"length\":" + ride.ticks() + ",\"level_seed\":" + ride.name().hashCode() + ",\"floor\":\"stone\"," + scenery
                + ",\"player\":[\"" + from[0] + " " + from[1] + " " + from[2] + "\",\"" + by[0] + " " + by[1] + " " + by[2] + "\",\"" + ride.mode() + "\"],\"boards\":" + boarded + ",\"hits\":" + hits + ",\"swaps\":" + swaps + ",\"shots\":" + shots + ",\"herd\":" + beasts + ",\"left\":" + java.util.Arrays.toString(left) + ",\n\"ticks\":" + ticks + "}";
        });
    }

    static final double[] STILL = {0, 0, 0};

    static List<Beast> pair(double x, double y, double z, float yaw, long seed, int parity) {
        return List.of(Beast.of("chicken", x, y, z).yaw(yaw).seeded(seed, parity), Beast.of("zombie", x, y, z).yaw(yaw).little().on(0).seeded(seed * 31 + 7, parity + 1));
    }

    static List<Beast> cavalry(double x, double y, double z, float yaw, long seed, int parity, String held) {
        return List.of(Beast.of("spider", x, y, z).yaw(yaw).seeded(seed, parity), Beast.of("skeleton", x, y, z).yaw(yaw).on(0).held(held).seeded(seed * 31 + 7, parity + 1));
    }

    static List<Beast> with(List<Beast> first, Beast... more) { List<Beast> all = new ArrayList<>(first); all.addAll(List.of(more)); return all; }

    static List<Ride> rides() {
        List<Ride> all = new ArrayList<>();
        all.add(new Ride("chasse", "normal", 18000, 160, new double[] {3.5, 64.0, 11.5}, STILL, "survival", List.of(), pair(0.5, 64.0, 0.5, 45.0f, 11, 2), List.of()));
        all.add(new Ride("poursuite", "hard", 18000, 200, new double[] {-4.5, 64.0, 6.5}, new double[] {0.09, 0.0, -0.05}, "survival", List.of("stone_slab 2 64 -3 4 64 6", "stone 6 64 -6 7 64 5", "oak_fence -2 64 0 -2 64 4"), pair(1.5, 64.0, -7.5, 200.0f, 12, 3), List.of()));
        all.add(new Ride("flanerie", "normal", 18000, 220, new double[] {6.5, 64.0, 5.5}, STILL, "creative", List.of("grass_block -8 63 -8 8 63 8"), pair(0.5, 64.0, 0.5, 10.0f, 13, 4), List.of()));
        all.add(new Ride("mort du cavalier", "normal", 18000, 180, new double[] {0.5, 64.0, 13.5}, STILL, "survival", List.of(), pair(0.5, 64.0, -2.5, 0.0f, 14, 6), List.of(new Hit(60, 1, 100.0f, false))));
        all.add(new Ride("mort de la monture", "normal", 18000, 180, new double[] {0.5, 64.0, 13.5}, STILL, "survival", List.of(), pair(0.5, 64.0, -2.5, 0.0f, 15, 7), List.of(new Hit(50, 0, 1.0f, true), new Hit(70, 0, 100.0f, true))));
        all.add(new Ride("mare", "normal", 18000, 220, new double[] {0.5, 64.0, 10.5}, STILL, "survival", List.of("water -5 61 -2 5 63 5"), pair(0.5, 64.0, -4.5, 0.0f, 16, 8), List.of()));
        all.add(new Ride("chute", "normal", 18000, 180, new double[] {0.5, 64.0, 9.5}, STILL, "survival", List.of("stone -2 64 -4 2 69 0"), pair(0.5, 70.0, -2.5, 0.0f, 17, 9), List.of()));
        all.add(new Ride("tunnel", "normal", 18000, 220, new double[] {0.5, 64.0, 9.5}, STILL, "survival", List.of("stone -6 64 0 6 67 4", "air 0 64 0 0 64 4"), pair(0.5, 64.0, -3.5, 0.0f, 18, 10), List.of()));
        all.add(new Ride("bousculade", "normal", 18000, 160, new double[] {0.5, 64.0, 18.5}, STILL, "survival", List.of("stone -2 64 -3 -2 65 3", "stone 2 64 -3 2 65 3"),
            with(pair(0.5, 64.0, -1.5, 0.0f, 19, 12), Beast.of("cow", 0.9, 64.0, 0.2).seeded(190, 14), Beast.of("chicken", 0.2, 64.0, -1.9).seeded(191, 15), Beast.of("zombie", 0.7, 64.0, -2.4).little().on(3).seeded(192, 16), Beast.of("zombie", 0.4, 64.0, 1.4).seeded(193, 17)), List.of()));
        all.add(new Ride("jour", "normal", 6000, 200, new double[] {0.5, 64.0, 12.5}, STILL, "survival", List.of("water 3 63 3 5 63 5"), pair(0.5, 64.0, -3.5, 0.0f, 20, 18), List.of()));
        all.add(new Ride("poussin", "normal", 18000, 180, new double[] {-5.5, 64.0, 8.5}, STILL, "survival", List.of(), List.of(Beast.of("chicken", 0.5, 64.0, 0.5).yaw(90.0f).aged(-70).seeded(21, 20), Beast.of("zombie", 0.5, 64.0, 0.5).yaw(90.0f).little().on(0).seeded(210, 21)), List.of()));
        all.add(new Ride("lance", "hard", 18000, 460, new double[] {0.5, 64.0, 9.5}, STILL, "survival", List.of(), List.of(Beast.of("chicken", 0.5, 64.0, -6.5).seeded(22, 22), Beast.of("zombie", 0.5, 64.0, -6.5).little().on(0).held("iron_spear").seeded(220, 23)), List.of()));
        all.add(new Ride("coups", "hard", 18000, 160, new double[] {0.5, 64.0, 7.5}, STILL, "survival", List.of(), pair(0.5, 64.0, 0.5, 0.0f, 23, 24), List.of(new Hit(30, 1, 2.0f, true), new Hit(55, 0, 1.0f, true), new Hit(56, 1, 1.0f, true), new Hit(90, 1, 3.0f, false), new Hit(110, 1, 30.0f, true))));
        all.add(new Ride("sur une araignee", "normal", 18000, 200, new double[] {4.5, 64.0, 11.5}, STILL, "survival", List.of("stone -3 64 4 8 65 4"), List.of(Beast.of("spider", 0.5, 64.0, -3.5).seeded(24, 26), Beast.of("zombie", 0.5, 64.0, -3.5).on(0).seeded(240, 27)), List.of(new Hit(150, 1, 100.0f, false))));
        all.add(new Ride("sur un cochon", "normal", 18000, 200, new double[] {0.5, 64.0, 9.5}, STILL, "survival", List.of("stone -2 64 -4 2 68 0"), List.of(Beast.of("pig", 0.5, 69.0, -2.5).seeded(25, 28), Beast.of("zombie", 0.5, 69.0, -2.5).little().on(0).seeded(250, 29)), List.of()));
        all.add(new Ride("poule deja en route", "normal", 18000, 260, new double[] {6.5, 64.0, 12.5}, STILL, "survival", List.of(), List.of(Beast.of("chicken", 0.5, 64.0, 0.5).seeded(26, 30), Beast.of("zombie", 2.5, 64.0, -5.5).little().on(0).seeded(260, 31)), List.of()).boardedLater());
        all.add(new Ride("au loin", "normal", 18000, 30, new double[] {0.5, 64.0, 100.5}, new double[] {0.0, 0.0, 2.0}, "survival", List.of(), pair(0.5, 64.0, 0.5, 0.0f, 27, 32), List.of()));
        all.add(new Ride("cavaliere", "normal", 18000, 300, new double[] {3.5, 64.0, 14.5}, STILL, "survival", List.of(), cavalry(0.5, 64.0, -3.5, 45.0f, 31, 40, "bow"), List.of()));
        all.add(new Ride("cavaliere et joueur en marche", "hard", 18000, 260, new double[] {-8.5, 64.0, 9.5}, new double[] {0.08, 0.0, -0.03}, "survival", List.of("stone_slab 2 64 -3 4 64 6", "stone 6 64 -6 7 64 5", "oak_fence -2 64 0 -2 64 4"), cavalry(1.5, 64.0, -5.5, 200.0f, 32, 43, "bow"), List.of()));
        all.add(new Ride("cavaliere a l epee", "normal", 18000, 180, new double[] {2.5, 64.0, 12.5}, STILL, "survival", List.of(), cavalry(0.5, 64.0, 0.5, 0.0f, 33, 44, "iron_sword"), List.of()));
        all.add(new Ride("cavaliere et mur", "normal", 18000, 240, new double[] {0.5, 64.0, 13.5}, STILL, "survival", List.of("stone -6 64 3 6 66 4", "water -3 63 -2 3 63 0"), cavalry(0.5, 64.0, -5.5, 0.0f, 34, 47, "bow"), List.of()));
        all.add(new Ride("squelette tue", "normal", 18000, 200, new double[] {0.5, 64.0, 11.5}, STILL, "survival", List.of(), cavalry(0.5, 64.0, 0.5, 0.0f, 35, 48, "bow"), List.of(new Hit(40, 1, 3.0f, true), new Hit(70, 1, 100.0f, true))));
        all.add(new Ride("araignee tuee", "normal", 18000, 240, new double[] {0.5, 64.0, 11.5}, STILL, "survival", List.of(), cavalry(0.5, 64.0, 0.5, 0.0f, 36, 51, "bow"), List.of(new Hit(45, 0, 2.0f, true), new Hit(80, 0, 100.0f, true))));
        all.add(new Ride("cavaliere au soleil", "normal", 6000, 260, new double[] {0.5, 64.0, 13.5}, STILL, "survival", List.of("stone -8 68 -8 8 68 1"), cavalry(0.5, 64.0, -2.5, 0.0f, 37, 52, "bow"), List.of(new Hit(90, 1, 1.0f, true))));
        all.add(new Ride("cavaliere sans joueur", "normal", 6000, 260, new double[] {4.5, 64.0, 9.5}, STILL, "creative", List.of("stone -8 68 2 8 68 8"), cavalry(0.5, 64.0, -6.5, 0.0f, 38, 55, "bow"), List.of()));
        all.add(new Ride("arc change", "hard", 18000, 260, new double[] {0.5, 64.0, 10.5}, STILL, "survival", List.of(), cavalry(0.5, 64.0, -1.5, 0.0f, 39, 56, "bow"), List.of()).swapping(new Swap(75, 1, "iron_sword"), new Swap(150, 1, "bow")));
        all.add(new Ride("arc repris en route", "normal", 18000, 200, new double[] {0.5, 64.0, 5.5}, new double[] {0.05, 0.0, 0.14}, "survival", List.of(), cavalry(0.5, 64.0, -5.5, 0.0f, 40, 59, "iron_sword"), List.of(new Hit(2, 1, 1.0f, true))).swapping(new Swap(37, 1, "bow"), new Swap(64, 1, "iron_sword"), new Swap(90, 1, "bow")));
        all.add(new Ride("squelette sous les poutres", "normal", 18000, 260, new double[] {0.5, 64.0, 10.5}, STILL, "survival", List.of("stone 2 65 -4 3 65 6", "stone -3 65 -4 -2 65 6"), List.of(Beast.of("skeleton", 0.5, 64.0, 0.5).held("bow").seeded(41, 62)), List.of()));
        return all;
    }

    static Mob fresh(String kind, boolean young) {
        Mob one = (Mob) BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse("minecraft:" + kind)).create(level, EntitySpawnReason.COMMAND);
        if (one instanceof AgeableMob aged) aged.setAge(young ? -24000 : 0); else if (young) one.setBaby(true);
        return one;
    }

    static String seats() {
        StringJoiner rows = new StringJoiner("\",\n\"", "[\n\"", "\"\n]\n");
        for (String kind : List.of("cow", "pig", "sheep", "chicken", "zombie", "spider", "creeper")) for (String over : List.of("zombie", "petit", "skeleton", "chicken", "spider", "cow")) for (float yaw : new float[] {0.0f, 33.3f, 250.0f}) for (boolean young : new boolean[] {false, true}) {
            if (young && List.of("spider", "creeper").contains(kind)) continue;
            clear();
            Mob mount = fresh(kind, young), rider = over.equals("petit") ? fresh("zombie", true) : fresh(over, false);
            mount.snapTo(3.7, 64.0, -5.2, yaw, 0.0f); mount.yBodyRot = yaw + 40.0f; mount.yHeadRot = yaw - 30.0f;
            rider.snapTo(3.7, 64.0, -5.2, 120.0f, 0.0f); rider.yBodyRot = 100.0f; rider.yHeadRot = 100.0f;
            if (!rider.startRiding(mount, false, false)) throw new IllegalStateException(kind + " " + over);
            mount.positionRider(rider);
            rider.rideTick();
            rows.add((young ? "petit_" : "") + kind + " " + over + " " + yaw + " " + rider.getX() + " " + rider.getY() + " " + rider.getZ() + " " + rider.yBodyRot);
        }
        return rows.toString();
    }

    public static void main(String[] args) throws Exception {
        Locale.setDefault(Locale.ROOT);
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25997", "online-mode=false", "level-type=minecraft\\:flat",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:128}],\"biome\"\\:\"minecraft\\:plains\"}",
            "max-tick-time=-1", "generate-structures=false", "level-seed=1", "view-distance=6", "simulation-distance=6", "pause-when-empty-seconds=0", "difficulty=hard", "spawn-monsters=true", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        server = running();
        while (server == null || !server.isReady()) { Thread.sleep(200); server = running(); }
        level = server.overworld();
        try {
            on(() -> { for (String rule : List.of("advance_time false", "advance_weather false", "spawn_mobs false", "random_tick_speed 0")) order("gamerule " + rule); player = visitor(); return null; });
            while (!on(() -> level.getChunkSource().isPositionTicking(player.chunkPosition().pack()))) Thread.sleep(200);
            Thread.sleep(1500);
            on(() -> { server.tickRateManager().setFrozen(true); server.tickRateManager().tick(); return null; });
            StringJoiner lives = new StringJoiner(",\n", "[\n", "\n]");
            for (Ride ride : rides()) lives.add(live(ride));
            StringJoiner columns = new StringJoiner("\",\"", "[\"", "\"]");
            for (String column : COLUMNS) columns.add(column);
            Files.writeString(Path.of(args[0]), "{\"columns\":" + columns + ",\"lives\":" + lives + "}\n");
            Files.writeString(Path.of(args[1]), on(RideProbe::seats));
        } catch (Throwable error) { error.printStackTrace(); }
        Runtime.getRuntime().halt(0);
    }
}
