import com.mojang.authlib.GameProfile;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import io.netty.channel.ChannelFutureListener;
import io.netty.channel.embedded.EmbeddedChannel;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Random;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.Callable;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.network.Connection;
import net.minecraft.network.PacketListener;
import net.minecraft.network.ProtocolInfo;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.BundlePacket;
import net.minecraft.network.protocol.Packet;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.common.ClientboundKeepAlivePacket;
import net.minecraft.network.protocol.common.ServerboundKeepAlivePacket;
import net.minecraft.network.protocol.game.ClientGamePacketListener;
import net.minecraft.network.protocol.game.ClientboundChunkBatchFinishedPacket;
import net.minecraft.network.protocol.game.ClientboundPlayerPositionPacket;
import net.minecraft.network.protocol.game.ClientboundSoundPacket;
import net.minecraft.network.protocol.game.GameProtocols;
import net.minecraft.network.protocol.game.ServerboundAcceptTeleportationPacket;
import net.minecraft.network.protocol.game.ServerboundChunkBatchReceivedPacket;
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerActionPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerInputPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.network.protocol.game.ServerboundSetCarriedItemPacket;
import net.minecraft.network.protocol.game.ServerboundUseItemPacket;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ClientInformation;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.util.RandomSource;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.player.Input;
import net.minecraft.world.entity.projectile.arrow.AbstractArrow;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.levelgen.LegacyRandomSource;
import net.minecraft.world.phys.Vec3;

public class ShootProbe {
    static final int FLOOR = 64;
    static final List<String> QUIET = List.of("LevelChunk", "ForgetLevel", "SetTime", "KeepAlive", "ChunkBatch", "LightUpdate", "ChunkCache", "Advancements", "Recipe", "PlayerInfo", "SystemChat", "TickingS", "TickingState", "AwardStats", "MoveEntity$Rot", "RotateHead", "ChunksBiomes", "Waypoint", "LowDisk", "DebugSample");
    static MinecraftServer server;
    static ServerLevel level;
    static StreamCodec<io.netty.buffer.ByteBuf, Packet<? super ClientGamePacketListener>> codec;
    static final List<String> log = new ArrayList<>();
    static boolean recording;

    static Field field(Class<?> type, String name) throws Exception {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    static MinecraftServer running() throws Exception {
        for (Thread thread : Thread.getAllStackTraces().keySet()) {
            if (!thread.getName().equals("Server thread")) continue;
            Object holder = field(Thread.class, "holder").get(thread);
            Object task = field(holder.getClass(), "task").get(holder);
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

    static <T> T on(Callable<T> work) throws Exception {
        AtomicReference<T> found = new AtomicReference<>();
        AtomicReference<Throwable> wrong = new AtomicReference<>();
        server.executeBlocking(() -> { try { found.set(work.call()); } catch (Throwable error) { wrong.set(error); } });
        if (wrong.get() != null) throw new IllegalStateException(wrong.get());
        return found.get();
    }

    static void order(String text) { server.getCommands().performPrefixedCommand(server.createCommandSourceStack().withSuppressedOutput(), text); }

    static class Line extends Connection {
        final String name;
        final List<Runnable> answers = new ArrayList<>();
        ServerPlayer player;

        Line(String name) { super(PacketFlow.SERVERBOUND); this.name = name; new EmbeddedChannel(this); }

        @Override public <T extends PacketListener> void setupInboundProtocol(ProtocolInfo<T> protocol, T listener) { }
        @Override public void setupOutboundProtocol(ProtocolInfo<?> protocol) { }
        @Override public void flushChannel() { }
        @Override public void tick() { player.connection.tick(); }
        @Override public void send(Packet<?> packet, ChannelFutureListener listener, boolean flush) { note(packet, ""); }

        void note(Packet<?> packet, String nest) {
            if (packet instanceof BundlePacket<?> bundle) {
                write("lot", "");
                for (Packet<?> part : bundle.subPackets()) note(part, "  ");
                write("fin du lot", "");
                return;
            }
            if (packet instanceof ClientboundKeepAlivePacket alive) answers.add(() -> player.connection.handleKeepAlive(new ServerboundKeepAlivePacket(alive.getId())));
            if (packet instanceof ClientboundChunkBatchFinishedPacket) answers.add(() -> player.connection.handleChunkBatchReceived(new ServerboundChunkBatchReceivedPacket(64.0f)));
            if (packet instanceof ClientboundPlayerPositionPacket moved) answers.add(() -> player.connection.handleAcceptTeleportPacket(new ServerboundAcceptTeleportationPacket(moved.id(), player.getX(), player.getY(), player.getZ(), player.getYRot(), player.getXRot())));
            if (packet instanceof ClientboundSoundPacket sound && name.equals("A")) {
                heard.add(new float[] {sound.getVolume(), sound.getPitch()});
                named.add(sound.getSound().getRegisteredName());
            }
            if (!recording) return;
            String title = packet.getClass().getName().replaceAll(".*\\.Clientbound|Packet", "");
            for (String quiet : QUIET) if (title.startsWith(quiet)) return;
            write(nest + title, bytes(packet) + (packet instanceof ClientboundSoundPacket sound ? " " + sound.getSound().getRegisteredName() + " " + sound.getVolume() + " " + sound.getPitch() : ""));
        }

        void write(String title, String rest) { if (recording) log.add(name + " " + title + " " + rest); }

        void answer() {
            List<Runnable> due = new ArrayList<>(answers);
            answers.clear();
            due.forEach(Runnable::run);
        }
    }

    @SuppressWarnings("unchecked")
    static String bytes(Packet<?> packet) {
        io.netty.buffer.ByteBuf out = Unpooled.buffer();
        codec.encode(out, (Packet<? super ClientGamePacketListener>) packet);
        String text = ByteBufUtil.hexDump(out);
        return text.length() > 400 ? text.substring(0, 400) + "..." + text.length() / 2 : text;
    }

    static Line join(String name, double x, double z) {
        GameProfile profile = new GameProfile(UUID.nameUUIDFromBytes(name.getBytes()), name);
        ServerPlayer one = new ServerPlayer(server, level, profile, ClientInformation.createDefault());
        Line line = new Line(name.substring(0, 1));
        line.player = one;
        server.getPlayerList().placeNewPlayer(line, one, CommonListenerCookie.createInitial(profile, false));
        server.getConnection().getConnections().add(line);
        one.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        order("tp " + name + " " + x + " " + FLOOR + " " + z + " 0 0");
        return line;
    }

    static Method step;

    static void tick(Line... lines) throws Exception {
        for (Line line : lines) {
            line.answer();
            line.player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
        }
        step.invoke(server, (BooleanSupplier) () -> false);
        if (recording) log.add("-- tick");
    }

    static void use(Line line, InteractionHand hand, float yaw, float pitch) {
        log.add("> use " + hand + " " + yaw + " " + pitch);
        line.player.connection.handleUseItem(new ServerboundUseItemPacket(hand, 7, yaw, pitch));
    }

    static void act(Line line, ServerboundPlayerActionPacket.Action action) {
        log.add("> " + action);
        line.player.connection.handlePlayerAction(new ServerboundPlayerActionPacket(action, BlockPos.ZERO, Direction.DOWN, 0));
    }

    static void release(Line line) { act(line, ServerboundPlayerActionPacket.Action.RELEASE_USE_ITEM); }

    static void move(Line line, double x, double y, double z, float yaw, float pitch, boolean ground) {
        line.player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.PosRot(x, y, z, yaw, pitch, ground, false));
    }

    static List<AbstractArrow> arrows() {
        List<AbstractArrow> found = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (one instanceof AbstractArrow arrow && !arrow.isRemoved()) found.add(arrow);
        found.sort((a, b) -> a.getId() - b.getId());
        return found;
    }

    static void sweep() {
        List<Entity> all = new ArrayList<>();
        for (Entity one : level.getAllEntities()) if (!(one instanceof ServerPlayer)) all.add(one);
        all.forEach(Entity::discard);
    }

    static Line alice;
    static Line bob;

    static void dress(String mode, String... items) {
        order("clear Alice");
        order("gamemode " + mode + " Alice");
        alice.player.connection.handleSetCarriedItem(new ServerboundSetCarriedItemPacket(0));
        for (String item : items) order("item replace entity Alice " + item);
    }

    interface Act { void run() throws Exception; }

    static void scene(String title, String mode, String[] items, Act act) throws Exception {
        recording = false;
        sweep();
        if (alice.player.isUsingItem()) alice.player.stopUsingItem();
        alice.player.getCooldowns().tick();
        dress(mode, items);
        order("tp Alice 0.5 64 0.5 0 0");
        for (int k = 0; k < 3; k++) tick(alice, bob);
        log.add("");
        log.add("=== " + title + " (" + mode + ") " + String.join(" | ", items));
        recording = true;
        act.run();
        recording = false;
    }

    static void ticks(int count) throws Exception { for (int k = 0; k < count; k++) tick(alice, bob); }

    static String[] of(String... items) { return items; }

    static void state(String title) {
        StringJoiner held = new StringJoiner(" ; ");
        for (int k = 0; k < alice.player.getInventory().getContainerSize(); k++) {
            ItemStack stack = alice.player.getInventory().getItem(k);
            if (!stack.isEmpty()) held.add(k + "=" + stack + " d" + stack.getDamageValue() + " " + stack.get(DataComponents.CHARGED_PROJECTILES));
        }
        log.add("  etat " + title + " leve=" + alice.player.isUsingItem() + " ticks=" + alice.player.getTicksUsingItem() + " | " + held);
        for (AbstractArrow arrow : arrows()) {
            net.minecraft.world.level.storage.TagValueOutput out = net.minecraft.world.level.storage.TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess());
            arrow.save(out);
            log.add("  fleche " + out.buildResult());
        }
    }

    static void frames(Path out) throws Exception {
        String bow = "weapon.mainhand with bow";
        String crossbow = "weapon.mainhand with crossbow";
        String quiver = "inventory.0 with arrow 5";
        InteractionHand main = InteractionHand.MAIN_HAND;
        InteractionHand off = InteractionHand.OFF_HAND;
        scene("arc plein", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(22); release(alice); state("tir"); ticks(7); });
        scene("arc 1 tick", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(1); release(alice); state("tir"); ticks(1); });
        scene("arc 2 ticks", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(2); release(alice); state("tir"); ticks(1); });
        scene("arc 3 ticks", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(3); release(alice); state("tir"); ticks(1); });
        scene("arc 19 ticks", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(19); release(alice); state("tir"); ticks(1); });
        scene("arc 20 ticks", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(1); });
        scene("arc sans fleche", "survival", of(bow), () -> { use(alice, main, 0, 0); ticks(1); release(alice); ticks(1); state("rien"); });
        scene("arc derniere fleche en main gauche", "survival", of(bow, "weapon.offhand with arrow 1"), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc creatif sans fleche", "creative", of(bow), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc creatif avec fleches", "creative", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc qui casse", "survival", of(bow + "[damage=383]", quiver), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc en main gauche", "survival", of("weapon.offhand with bow", quiver), () -> { use(alice, off, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc et case changee", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(5); log.add("> case 1"); alice.player.connection.handleSetCarriedItem(new ServerboundSetCarriedItemPacket(1)); state("case"); ticks(2); release(alice); ticks(1); state("fin"); });
        scene("arc et mains echangees", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(5); act(alice, ServerboundPlayerActionPacket.Action.SWAP_ITEM_WITH_OFFHAND); state("echange"); ticks(2); });
        scene("deux arcs echanges", "survival", of(bow, "weapon.offhand with bow[damage=9]", quiver), () -> { use(alice, main, 0, 0); ticks(5); act(alice, ServerboundPlayerActionPacket.Action.SWAP_ITEM_WITH_OFFHAND); state("echange"); ticks(2); });
        scene("arc jete", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(5); act(alice, ServerboundPlayerActionPacket.Action.DROP_ITEM); state("jet"); ticks(2); state("apres"); });
        scene("arc et munition retiree", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(20); order("clear Alice arrow"); release(alice); state("rien"); ticks(2); });
        scene("arc et mort", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(5); order("damage Alice 100 generic"); state("mort"); release(alice); ticks(2); alice.player.connection.handleClientCommand(new net.minecraft.network.protocol.game.ServerboundClientCommandPacket(net.minecraft.network.protocol.game.ServerboundClientCommandPacket.Action.PERFORM_RESPAWN)); alice.player = server.getPlayerList().getPlayerByName("Alice"); alice.player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket()); ticks(2); state("retour"); });
        scene("arc deux utilisations", "survival", of(bow, quiver), () -> { use(alice, main, 0, 0); ticks(5); use(alice, main, 0, 0); ticks(3); state("encore"); release(alice); ticks(1); });
        scene("arc et rotation dans use_item", "survival", of(bow, quiver), () -> { use(alice, main, 90, 20); state("regard " + alice.player.getYRot() + " " + alice.player.getXRot() + " " + alice.player.getYHeadRot()); ticks(20); log.add("> rotation"); alice.player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Rot(45, 10, true, false)); release(alice); state("tir"); ticks(2); });
        scene("arc fleche a effet", "survival", of(bow, "inventory.0 with tipped_arrow[potion_contents={potion:\"minecraft:swiftness\"}] 3"), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc fleche lumineuse", "survival", of(bow, "inventory.0 with spectral_arrow 3"), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc infinite", "survival", of(bow + "[enchantments={infinity:1,flame:1,power:5,punch:2,unbreaking:3}]", quiver), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arc a tirs multiples", "survival", of(bow + "[enchantments={multishot:1}]", quiver), () -> { use(alice, main, 0, 0); ticks(20); release(alice); state("tir"); ticks(2); });
        scene("arbalete", "survival", of(crossbow, quiver), () -> { use(alice, main, 0, 0); ticks(24); state("24"); ticks(1); state("25"); ticks(1); state("26"); ticks(2); release(alice); ticks(2); state("relachee"); use(alice, main, 0, 0); state("tir"); ticks(7); state("fin"); });
        scene("arbalete relachee trop tot", "survival", of(crossbow, quiver), () -> { use(alice, main, 0, 0); ticks(25); release(alice); state("tot"); ticks(2); });
        scene("arbalete relachee au tick 26", "survival", of(crossbow, quiver), () -> { use(alice, main, 0, 0); ticks(26); release(alice); state("juste"); ticks(1); use(alice, main, 0, 0); ticks(1); });
        for (int level = 1; level <= 5; level++) {
            String quick = crossbow + "[enchantments={quick_charge:" + level + "}]";
            scene("arbalete charge rapide " + level, "survival", of(quick, quiver), () -> { use(alice, main, 0, 0); ticks(24); release(alice); ticks(1); state("chargee"); });
        }
        scene("arbalete tenue puis rappuyee sans relacher", "survival", of(crossbow, quiver), () -> { use(alice, main, 0, 0); ticks(28); use(alice, main, 0, 0); state("tir"); ticks(2); state("fin"); });
        scene("arbalete sans fleche", "survival", of(crossbow), () -> { use(alice, main, 0, 0); ticks(2); state("rien"); });
        scene("arbalete creative", "creative", of(crossbow), () -> { use(alice, main, 0, 0); ticks(27); release(alice); state("chargee"); ticks(1); use(alice, main, 0, 0); state("tir"); ticks(2); });
        scene("arbalete munition retiree en route", "survival", of(crossbow, quiver), () -> { use(alice, main, 0, 0); ticks(20); order("clear Alice arrow"); ticks(8); state("vide"); order("item replace entity Alice inventory.0 with arrow 2"); ticks(2); state("rendue"); release(alice); ticks(1); });
        scene("arbalete tirs multiples et casse", "survival", of(crossbow + "[damage=463,enchantments={multishot:1,quick_charge:3}]", quiver), () -> { use(alice, main, 0, 0); ticks(12); release(alice); ticks(1); state("chargee"); use(alice, main, 0, 0); state("tir"); ticks(2); state("fin"); });
        scene("arbalete tirs multiples perforante", "survival", of(crossbow + "[enchantments={multishot:1,quick_charge:3,piercing:4}]", quiver), () -> { use(alice, main, 0, 0); ticks(12); release(alice); ticks(1); state("chargee"); log.add("> rotation"); alice.player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Rot(90, 30, true, false)); use(alice, main, 90, 30); state("tir"); ticks(7); state("fin"); });
        scene("arbalete en main gauche", "survival", of("weapon.offhand with crossbow[enchantments={quick_charge:3}]", quiver), () -> { use(alice, off, 0, 0); ticks(12); release(alice); ticks(1); state("chargee"); use(alice, off, 0, 0); state("tir"); ticks(2); });
        scene("arbalete fusee en main gauche", "survival", of(crossbow + "[enchantments={quick_charge:3}]", quiver, "weapon.offhand with firework_rocket 3"), () -> { use(alice, main, 0, 0); ticks(12); release(alice); ticks(1); state("chargee"); });
        scene("arbalete chargee, bouclier leve", "survival", of(crossbow + "[charged_projectiles=[{id:\"arrow\"}]]", "weapon.offhand with shield", quiver), () -> { use(alice, off, 0, 0); ticks(3); use(alice, main, 0, 0); state("tir"); ticks(2); state("fin"); });
        scene("arbalete chargee, spectateur", "spectator", of(crossbow + "[charged_projectiles=[{id:\"arrow\"}]]", quiver), () -> { use(alice, main, 0, 0); state("rien"); ticks(2); });
        scene("arbalete qui casse sur un seul tir", "survival", of(crossbow + "[damage=464,charged_projectiles=[{id:\"arrow\"}]]", quiver), () -> { use(alice, main, 0, 0); state("tir"); ticks(2); state("fin"); });
        scene("arbalete munition a effet", "survival", of(crossbow + "[enchantments={quick_charge:3,multishot:1}]", "weapon.offhand with tipped_arrow[potion_contents={potion:\"minecraft:swiftness\"}] 3"), () -> { use(alice, main, 0, 0); ticks(12); release(alice); ticks(1); state("chargee"); use(alice, main, 0, 0); state("tir"); ticks(2); });
        scene("arbalete en aventure", "adventure", of(crossbow + "[charged_projectiles=[{id:\"arrow\"}]]", quiver), () -> { use(alice, main, 0, 0); state("tir"); ticks(1); });
        for (int late : new int[] {3, 7, 10}) scene("deux arbaletes, Bob " + late + " ticks apres", "survival", of(crossbow, quiver), () -> {
            order("item replace entity Bob weapon.mainhand with crossbow");
            order("item replace entity Bob inventory.0 with arrow 5");
            use(alice, main, 0, 0);
            ticks(late);
            use(bob, main, 0, 0);
            ticks(30);
            release(alice);
            release(bob);
            order("clear Bob");
            ticks(1);
        });
        Files.write(out, log);
    }

    static final long MIX = 0x5DEECE66DL;
    static final long MASK = (1L << 48) - 1;
    static final long UNMIX = java.math.BigInteger.valueOf(MIX).modInverse(java.math.BigInteger.ONE.shiftLeft(48)).longValue();

    static long state(RandomSource source) throws Exception { return ((AtomicLong) field(LegacyRandomSource.class, "seed").get(source)).get(); }

    static long before(long state, int draws) {
        for (int k = 0; k < draws; k++) state = (state - 11) * UNMIX & MASK;
        return state ^ MIX;
    }

    static RandomSource levels() throws Exception {
        for (Class<?> type = level.getClass(); type != null; type = type.getSuperclass())
            for (Field field : type.getDeclaredFields())
                if (field.getName().equals("random")) { field.setAccessible(true); return (RandomSource) field.get(level); }
        throw new IllegalStateException("random");
    }

    static class Digest {
        long value = 0xcbf29ce484222325L;
        void add(long word) { for (int k = 0; k < 8; k++) { value ^= word >>> 8 * k & 255; value *= 0x100000001b3L; } }
        void add(double side) { add(Double.doubleToRawLongBits(side)); }
        void add(float side) { add((long) Float.floatToRawIntBits(side) & 0xffffffffL); }
    }

    static final List<float[]> heard = new ArrayList<>();

    static double grid(Random dice, double span) { return dice.nextInt((int) (span * 4096)) / 4096.0; }

    static void shots(Path out, int bows, int crossbows) throws Exception {
        Random dice = new Random(20261223);
        StringJoiner rows = new StringJoiner(",\n", "[\n", "\n]");
        ServerPlayer one = alice.player;
        for (int k = 0; k < bows + crossbows; k++) {
            boolean crossbow = k >= bows;
            int multishot = crossbow ? dice.nextInt(4) : Math.max(0, dice.nextInt(5) - 2);
            int unbreaking = Math.max(0, dice.nextInt(6) - 2);
            int piercing = crossbow ? dice.nextInt(5) : 0;
            int flame = crossbow ? 0 : dice.nextInt(2);
            int worn = dice.nextInt(8) == 0 ? (crossbow ? 465 : 384) - 1 - dice.nextInt(3) : 0;
            boolean creative = dice.nextInt(6) == 0;
            boolean sneaking = dice.nextInt(3) == 0;
            StringJoiner levels = new StringJoiner(",", "{", "}");
            if (multishot > 0) levels.add("multishot:" + multishot);
            if (unbreaking > 0) levels.add("unbreaking:" + unbreaking);
            if (piercing > 0) levels.add("piercing:" + piercing);
            if (flame > 0) levels.add("flame:" + flame);
            StringJoiner charge = new StringJoiner(",", "[", "]");
            for (int j = 0; j < 1 + 2 * multishot; j++) charge.add(j == 0 ? "{id:\"arrow\"}" : "{id:\"arrow\",components:{intangible_projectile:{}}}");
            dress(creative ? "creative" : "survival", "weapon.mainhand with " + (crossbow ? "crossbow" : "bow") + "[damage=" + worn + ",enchantments=" + levels + (crossbow ? ",charged_projectiles=" + charge : "") + "]", "inventory.0 with arrow 9");
            double x = grid(dice, 6) - 3, z = grid(dice, 6) - 3;
            one.snapTo(x, FLOOR, z, 0, 0);
            one.connection.resetPosition();
            one.connection.handlePlayerInput(new ServerboundPlayerInputPacket(new Input(false, false, false, false, false, sneaking, false)));
            float head = dice.nextFloat() * 720 - 360, sent = head;
            one.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Rot(head, 0, true, false));
            int held = crossbow ? 1 : 3 + dice.nextInt(20);
            if (!crossbow) one.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, head, 0));
            for (int j = 0; j < held; j++) tick(alice, bob);
            if (one.yHeadRot != one.getYRot()) throw new IllegalStateException("tete " + one.yHeadRot + " " + one.getYRot());
            float yaw = dice.nextFloat() * 720 - 360, pitch = dice.nextInt(12) == 0 ? (dice.nextBoolean() ? 90 : -90) : dice.nextInt(20) == 0 ? dice.nextFloat() * 800 - 400 : dice.nextFloat() * 180 - 90;
            boolean ground = dice.nextBoolean();
            boolean still = dice.nextInt(4) == 0;
            double[] step = still ? new double[3] : new double[] {grid(dice, 0.5) - 0.25, ground ? 0 : grid(dice, 0.5), grid(dice, 0.5) - 0.25};
            move(alice, x + step[0], FLOOR + step[1], z + step[2], yaw, pitch, ground);
            Vec3 drift = one.getKnownMovement();
            long sky = dice.nextInt(), own = dice.nextInt();
            levels().setSeed(sky);
            one.getRandom().setSeed(own);
            heard.clear();
            if (crossbow) {
                float turned = dice.nextFloat() * 720 - 360;
                one.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, turned, pitch));
            } else release(alice);
            log.clear();
            Digest digest = new Digest();
            StringJoiner seeds = new StringJoiner(",", "[", "]");
            StringJoiner detail = new StringJoiner(",", "[", "]");
            for (AbstractArrow arrow : arrows()) {
                seeds.add(Long.toString(before(state(arrow.getRandom()), 12)));
                Vec3 at = arrow.position(), speed = arrow.getDeltaMovement();
                for (double side : new double[] {at.x, at.y, at.z, speed.x, speed.y, speed.z}) digest.add(side);
                digest.add(arrow.getYRot());
                digest.add(arrow.getXRot());
                digest.add((long) arrow.pickup.ordinal());
                digest.add(arrow.isCritArrow() ? 1L : 0L);
                digest.add((long) arrow.getPierceLevel());
                digest.add((long) arrow.getRemainingFireTicks());
                detail.add("[" + speed.x + "," + speed.y + "," + speed.z + "," + arrow.getYRot() + "," + arrow.getXRot() + "]");
            }
            ItemStack left = one.getMainHandItem();
            digest.add(left.isEmpty() ? -1L : left.getDamageValue());
            for (float[] sound : heard) { digest.add(sound[0]); digest.add(sound[1]); }
            digest.add(state(one.getRandom()));
            rows.add("[" + (crossbow ? 1 : 0) + "," + multishot + "," + unbreaking + "," + piercing + "," + flame + "," + worn + "," + (creative ? 1 : 0) + "," + (sneaking ? 1 : 0) + "," + held + ",[" + one.getX() + "," + one.getY() + "," + one.getZ() + "]," + (crossbow ? sent : yaw) + "," + pitch + ",[" + drift.x + "," + drift.y + "," + drift.z + "]," + (one.onGround() ? 1 : 0) + "," + sky + "," + own + "," + seeds + ",\"" + Long.toHexString(digest.value) + "\"" + (k % 40 == 0 ? "," + detail : "") + "]");
            sweep();
        }
        Files.writeString(out, "{\"columns\":[\"crossbow\",\"multishot\",\"unbreaking\",\"piercing\",\"flame\",\"worn\",\"creative\",\"sneaking\",\"held\",\"feet\",\"yaw\",\"pitch\",\"drift\",\"ground\",\"level\",\"shooter\",\"seeds\",\"digest\",\"detail\"],\"shots\":" + rows + "}\n");
    }

    static String held(ServerPlayer one) {
        StringJoiner found = new StringJoiner(",", "[", "]");
        for (int k = 0; k < 41; k++) {
            ItemStack stack = one.getInventory().getItem(k);
            if (!stack.isEmpty() && stack.is(net.minecraft.tags.ItemTags.ARROWS)) found.add("[" + k + ",\"" + BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath() + "\"," + stack.getCount() + "]");
        }
        return found.toString();
    }

    static String loosed() {
        StringJoiner found = new StringJoiner(",", "[", "]");
        for (AbstractArrow arrow : arrows()) found.add("[\"" + BuiltInRegistries.ITEM.getKey(arrow.getPickupItemStackOrigin().getItem()).getPath() + "\"," + arrow.pickup.ordinal() + "," + (arrow.getPickupItemStackOrigin().has(DataComponents.INTANGIBLE_PROJECTILE) ? 1 : 0) + "]");
        return found.toString();
    }

    static String spend(String weapon, String mode, String levels, String[] ammo) throws Exception {
        List<String> items = new ArrayList<>(List.of("weapon.mainhand with " + weapon + "[enchantments=" + levels + "]"));
        items.addAll(List.of(ammo));
        dress(mode, items.toArray(new String[0]));
        String had = held(alice.player);
        alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
        ticks(weapon.equals("bow") ? 20 : 25);
        release(alice);
        if (weapon.equals("crossbow")) alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
        String row = "[\"" + weapon + "\",\"" + mode + "\"," + (levels.contains("infinity") ? 1 : 0) + "," + (levels.contains("multishot") ? 1 : 0) + "," + had + "," + held(alice.player) + "," + loosed() + "," + alice.player.getMainHandItem().getDamageValue() + "]";
        if (alice.player.isUsingItem()) alice.player.stopUsingItem();
        ticks(1);
        sweep();
        log.clear();
        return row;
    }

    static void ammo(Path out) throws Exception {
        String[] kinds = {"arrow", "tipped_arrow", "spectral_arrow"};
        StringJoiner rows = new StringJoiner(",\n", "[\n", "\n]");
        for (String weapon : new String[] {"bow", "crossbow"}) for (String mode : new String[] {"survival", "creative"}) for (String kind : kinds) for (int infinity = 0; infinity < 2; infinity++) for (int multishot = 0; multishot < 2; multishot++) {
            StringJoiner levels = new StringJoiner(",", "{", "}");
            if (infinity > 0) levels.add("infinity:1");
            if (multishot > 0) levels.add("multishot:1");
            rows.add(spend(weapon, mode, levels.toString(), new String[] {"inventory.4 with " + kind + " 5"}));
        }
        StringJoiner places = new StringJoiner(",\n", "[\n", "\n]");
        Random dice = new Random(48);
        String[] spots = {"weapon.offhand", "hotbar.1", "hotbar.8", "inventory.0", "inventory.13", "inventory.26", "armor.feet", "armor.legs", "armor.chest", "armor.head"};
        for (int k = 0; k < 80; k++) {
            List<String> items = new ArrayList<>();
            for (String spot : spots) if (dice.nextInt(4) == 0) items.add(spot + " with " + kinds[dice.nextInt(3)] + " " + (1 + dice.nextInt(2)));
            String weapon = dice.nextBoolean() ? "bow" : "crossbow", mode = dice.nextInt(5) == 0 ? "creative" : "survival";
            StringJoiner levels = new StringJoiner(",", "{", "}");
            if (dice.nextInt(3) == 0) levels.add("infinity:1");
            if (dice.nextInt(3) == 0) levels.add("multishot:1");
            places.add(spend(weapon, mode, levels.toString(), items.toArray(new String[0])));
        }
        StringJoiner loads = new StringJoiner(",\n", "[\n", "\n]");
        for (int level = 0; level <= 6; level++) {
            StringJoiner sounds = new StringJoiner(",", "[", "]");
            dress("survival", "weapon.mainhand with crossbow" + (level > 0 ? "[enchantments={quick_charge:" + level + "}]" : ""), "inventory.0 with arrow 9");
            alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
            for (int k = 1; k <= 30; k++) {
                named.clear();
                ticks(1);
                for (String name : named) sounds.add("[" + k + ",\"" + name + "\"]");
            }
            alice.player.stopUsingItem();
            int first = -1;
            for (int k = 0; k <= 30 && first < 0; k++) {
                dress("survival", "weapon.mainhand with crossbow" + (level > 0 ? "[enchantments={quick_charge:" + level + "}]" : ""), "inventory.0 with arrow 9");
                alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
                ticks(k);
                release(alice);
                if (!alice.player.getMainHandItem().get(DataComponents.CHARGED_PROJECTILES).isEmpty()) first = k;
                ticks(1);
            }
            loads.add("[" + level + "," + sounds + "," + first + "]");
        }
        StringJoiner saved = new StringJoiner(",\n", "[\n", "\n]");
        for (String mode : new String[] {"survival", "creative"}) for (String kind : kinds) for (int multishot = 0; multishot < 2; multishot++) {
            dress(mode, "weapon.mainhand with crossbow" + (multishot > 0 ? "[enchantments={multishot:1}]" : ""), "inventory.0 with " + kind + (kind.equals("tipped_arrow") ? "[potion_contents={potion:\"minecraft:swiftness\"}]" : "") + " 5");
            alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
            ticks(25);
            release(alice);
            net.minecraft.world.level.storage.TagValueOutput kept = net.minecraft.world.level.storage.TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess());
            kept.store("stack", ItemStack.CODEC, alice.player.getMainHandItem());
            java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
            net.minecraft.nbt.NbtIo.write(kept.buildResult(), new java.io.DataOutputStream(bytes));
            saved.add("[\"" + mode + "\",\"" + kind + "\"," + multishot + ",\"" + java.util.HexFormat.of().formatHex(bytes.toByteArray()) + "\"]");
            ticks(1);
        }
        StringJoiner sizes = new StringJoiner(",", "[", "]");
        for (int size : new int[] {1, 1023, 1024, 1025, 4000}) {
            dress("creative", "weapon.mainhand with crossbow[charged_projectiles=[" + String.join(",", java.util.Collections.nCopies(size, "{id:\"arrow\"}")) + "]]");
            sweep();
            alice.player.connection.handleUseItem(new ServerboundUseItemPacket(InteractionHand.MAIN_HAND, 7, 0, 0));
            sizes.add("[" + size + "," + arrows().size() + "]");
            sweep();
            ticks(1);
        }
        Files.writeString(out, "{\"kinds\":" + rows + ",\n\"places\":" + places + ",\n\"loads\":" + loads + ",\n\"saved\":" + saved + ",\n\"sizes\":" + sizes + "}\n");
    }

    static final List<String> named = new ArrayList<>();

    public static void main(String[] args) throws Exception {
        Locale.setDefault(Locale.ROOT);
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25996", "online-mode=false", "level-type=minecraft\\:flat",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:128}],\"biome\"\\:\"minecraft\\:plains\"}", "allow-flight=true", "spawn-protection=0",
            "max-tick-time=-1", "generate-structures=false", "level-seed=1", "view-distance=6", "simulation-distance=6", "pause-when-empty-seconds=0", "difficulty=normal", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        server = running();
        while (server == null || !server.isReady()) { Thread.sleep(200); server = running(); }
        level = server.overworld();
        codec = GameProtocols.CLIENTBOUND_TEMPLATE.bind(RegistryFriendlyByteBuf.decorator(server.registryAccess())).codec();
        step = MinecraftServer.class.getDeclaredMethod("tickServer", BooleanSupplier.class);
        step.setAccessible(true);
        try {
            on(() -> {
                for (String rule : List.of("advance_time false", "advance_weather false", "spawn_mobs false", "random_tick_speed 0", "natural_health_regeneration false")) order("gamerule " + rule);
                alice = join("Alice", 0.5, 0.5);
                bob = join("Bob", 4.5, 0.5);
                return null;
            });
            for (int wait = 0; wait < 60; wait++) { on(() -> { alice.answer(); bob.answer(); return null; }); Thread.sleep(100); }
            Path out = Path.of(args[1]);
            on(() -> {
                switch (args[0]) {
                    case "trames" -> frames(out);
                    case "munitions" -> ammo(out);
                    case "tirs" -> shots(out, Integer.parseInt(args[2]), Integer.parseInt(args[3]));
                    default -> throw new IllegalArgumentException(args[0]);
                }
                return null;
            });
        } catch (Throwable error) { error.printStackTrace(); }
        Runtime.getRuntime().halt(0);
    }
}
