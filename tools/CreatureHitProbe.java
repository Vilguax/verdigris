import com.mojang.authlib.GameProfile;
import io.netty.channel.embedded.EmbeddedChannel;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import java.util.StringJoiner;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ServerboundAttackPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerActionPacket;
import net.minecraft.network.protocol.game.ServerboundPlayerLoadedPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.animal.Animal;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.level.GameType;
import net.minecraft.world.phys.Vec3;

public class CreatureHitProbe {
    static Random DICE;
    static final String[] KINDS = {"cow", "pig", "sheep", "chicken"};
    static final String[] ARMS = {"", "iron_sword", "diamond_sword", "diamond_sword", "iron_axe", "stone_shovel", "mace", "iron_spear", "iron_spear"};
    static final String[] SPELLS = {"sharpness", "knockback", "fire_aspect", "looting", "sweeping_edge", "smite", "bane_of_arthropods"};
    static MinecraftServer server;
    static ServerLevel level;
    static ServerPlayer player;

    record Beast(Animal body, String before, float health, Vec3 pace) {}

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

    static String text(Object value) { return "\"" + value + "\""; }

    static int bit(boolean value) { return value ? 1 : 0; }

    static String vector(Vec3 at) { return "[" + text(at.x) + "," + text(at.y) + "," + text(at.z) + "]"; }

    static double around(double middle, double spread) { return Math.rint((middle + (DICE.nextDouble() * 2 - 1) * spread) * 256) / 256; }

    static ItemStack weapon(String name, StringJoiner spells) {
        if (name.isEmpty()) return ItemStack.EMPTY;
        ItemStack stack = new ItemStack(BuiltInRegistries.ITEM.getValue(Identifier.withDefaultNamespace(name)));
        for (String spell : SPELLS) {
            if (DICE.nextInt(4) != 0) continue;
            int rank = 1 + DICE.nextInt(3);
            var key = ResourceKey.create(Registries.ENCHANTMENT, Identifier.withDefaultNamespace(spell));
            stack.enchant(server.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(key), rank);
            spells.add(text(spell) + ":" + rank);
        }
        return stack;
    }

    static Beast beast(Vec3 at) {
        String kind = KINDS[DICE.nextInt(4)];
        EntityType<?> type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.withDefaultNamespace(kind));
        Animal body = (Animal) type.create(level, EntitySpawnReason.COMMAND);
        boolean young = DICE.nextInt(6) == 0;
        body.setAge(young ? -24000 : 0);
        body.snapTo(at.x, at.y, at.z, 0, 0);
        level.addFreshEntity(body);
        float earlier = DICE.nextInt(3) == 0 ? 1 + DICE.nextInt(3) : 0;
        int guard = 0;
        if (earlier > 0) {
            body.setHealth(body.getMaxHealth());
            body.hurtServer(level, level.damageSources().generic(), earlier);
            guard = 1 + DICE.nextInt(20);
        }
        body.damageCooldownTime = guard;
        body.hurtTime = 0;
        body.setHealth(DICE.nextInt(3) == 0 ? 1 + DICE.nextInt(4) : body.getMaxHealth());
        body.setRemainingFireTicks(DICE.nextInt(3) == 0 ? DICE.nextInt(200) : 0);
        boolean ground = DICE.nextInt(4) != 0;
        body.setOnGround(ground);
        body.setDeltaMovement(around(0, 0.1), ground ? -0.0784000015258789 : around(0, 0.2), around(0, 0.1));
        long seed = DICE.nextInt(1 << 20);
        body.getRandom().setSeed(seed);
        String before = "[" + text(kind) + "," + bit(young) + "," + vector(body.position()) + "," + vector(body.getDeltaMovement()) + ","
            + bit(ground) + "," + body.getHealth() + "," + body.getRemainingFireTicks() + "," + guard + "," + earlier + "," + seed + ",";
        return new Beast(body, before, body.getHealth(), body.getDeltaMovement());
    }

    static String after(Beast beast) {
        Animal body = beast.body;
        boolean same = body.getHealth() == beast.health && body.getDeltaMovement().equals(beast.pace) && body.hurtTime == 0;
        return beast.before + (same ? "null]" : "[" + text(body.getHealth()) + "," + vector(body.getDeltaMovement()) + ","
            + body.getRemainingFireTicks() + "," + body.damageCooldownTime + "," + body.hurtTime + "," + body.getLastHurtByPlayerMemoryTime()
            + "," + body.getRandom().nextInt() + "]]");
    }

    static String round() {
        String arm = ARMS[DICE.nextInt(ARMS.length)];
        StringJoiner spells = new StringJoiner(",", "{", "}");
        ItemStack held = weapon(arm, spells);
        player.setSprinting(false);
        player.setItemInHand(InteractionHand.MAIN_HAND, held);
        player.doTick();
        player.doTick();
        player.resetAttackStrengthTicker();
        int ticks = DICE.nextInt(3) == 0 ? DICE.nextInt(20) : 30;
        for (int tick = 0; tick < ticks; tick++) player.doTick();
        Vec3 at = new Vec3(around(8, 0.5), 64, around(8, 0.5));
        float yaw = (float) around(0, 180);
        boolean spear = arm.equals("iron_spear");
        double ahead = Math.toRadians(yaw);
        double far = spear ? around(2.6, 1.2) : around(1.7, 0.7);
        Vec3 before = at.add(-Math.sin(ahead) * far, 0, Math.cos(ahead) * far);
        List<Beast> beasts = new ArrayList<>();
        int count = 1 + DICE.nextInt(4);
        for (int index = 0; index < count; index++) {
            double spread = index == 0 ? 0.2 : spear ? 1 : 1.6;
            beasts.add(beast(new Vec3(around(before.x, spread), 64 + (DICE.nextInt(3) == 0 ? DICE.nextInt(8) / 16.0 : 0), around(before.z, spread))));
        }
        float pitch = (float) (spear ? around(15, 20) : around(0, 30));
        player.absSnapTo(at.x, at.y, at.z, yaw, pitch);
        player.setYHeadRot(yaw);
        boolean fast = DICE.nextInt(3) == 0;
        boolean airborne = DICE.nextInt(3) == 0;
        player.setSprinting(fast);
        player.setOnGround(!airborne);
        player.fallDistance = airborne ? DICE.nextInt(8) * 0.9 : 0;
        player.setKnownMovement(Vec3.ZERO);
        player.setDeltaMovement(around(0, 0.1), airborne ? -0.4 : -0.0784000015258789, around(0, 0.1));
        String head = "[" + text(arm) + "," + spells + "," + ticks + "," + text(player.getAttackStrengthScale(0.5f)) + "," + vector(at) + "," + yaw
            + "," + pitch + "," + bit(fast) + "," + bit(!airborne) + "," + text(player.fallDistance) + "," + vector(player.getDeltaMovement()) + ",";
        if (spear) {
            player.connection.handlePlayerAction(new ServerboundPlayerActionPacket(ServerboundPlayerActionPacket.Action.STAB, BlockPos.ZERO, Direction.DOWN, 1));
        } else {
            player.connection.handleAttack(new ServerboundAttackPacket(beasts.get(0).body.getId()));
        }
        StringJoiner shown = new StringJoiner(",", "[", "]");
        for (Beast beast : beasts) shown.add(after(beast));
        String tail = ",[" + vector(player.getDeltaMovement()) + "," + bit(player.isSprinting()) + "," + player.getMainHandItem().getDamageValue() + "]]";
        List<Entity> litter = new ArrayList<>();
        level.getAllEntities().forEach(entity -> { if (entity != player) litter.add(entity); });
        litter.forEach(Entity::discard);
        return head + shown + tail;
    }

    static void enter() {
        level = server.overworld();
        CommonListenerCookie cookie = CommonListenerCookie.createInitial(new GameProfile(new UUID(0, 1), "Sonde"), false);
        player = new ServerPlayer(server, level, cookie.gameProfile(), cookie.clientInformation());
        Connection connection = new Connection(PacketFlow.SERVERBOUND);
        new EmbeddedChannel(connection);
        server.getPlayerList().placeNewPlayer(connection, player, cookie);
        player.setGameMode(GameType.SURVIVAL);
        player.connection.handleAcceptPlayerLoad(new ServerboundPlayerLoadedPacket());
        player.absSnapTo(8, 64, 8, 0, 0);
    }

    static void order(String text) { server.getCommands().performPrefixedCommand(server.createCommandSourceStack(), text); }

    public static void main(String[] args) throws Exception {
        Files.writeString(Path.of("eula.txt"), "eula=true\n");
        Files.writeString(Path.of("server.properties"), String.join("\n", "server-ip=127.0.0.1", "server-port=25999", "online-mode=false",
            "level-seed=1", "level-type=minecraft\\:flat", "max-tick-time=-1", "generate-structures=false", "spawn-protection=0",
            "generator-settings={\"layers\"\\:[{\"block\"\\:\"minecraft\\:air\",\"height\"\\:127},{\"block\"\\:\"minecraft\\:stone\",\"height\"\\:1}],\"biome\"\\:\"minecraft\\:the_void\"}", ""));
        net.minecraft.server.Main.main(new String[] {"nogui"});
        while (server == null || !server.isReady()) { Thread.sleep(200); server = running(); }
        server.executeBlocking(() -> order("forceload add -16 -16 31 31"));
        Thread.sleep(3000);
        server.executeBlocking(CreatureHitProbe::enter);
        Thread.sleep(1000);
        int rounds = Integer.parseInt(args[1]);
        DICE = new Random(Long.parseLong(args[2]));
        StringJoiner cases = new StringJoiner(",\n", "[\n", "\n]\n");
        server.executeBlocking(() -> { for (int index = 0; index < rounds; index++) cases.add(round()); });
        Files.writeString(Path.of(args[0]), cases.toString());
        Runtime.getRuntime().halt(0);
    }
}
