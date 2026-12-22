import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.serialization.Lifecycle;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Predicate;
import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.*;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.*;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.sounds.*;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.RandomSource;
import net.minecraft.util.debug.ServerDebugSubscribers;
import net.minecraft.world.attribute.EnvironmentAttributeSystem;
import net.minecraft.world.damagesource.*;
import net.minecraft.world.entity.*;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.flag.*;
import net.minecraft.world.item.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.border.WorldBorder;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.dimension.*;
import net.minecraft.world.level.entity.EntityTypeTest;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.*;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.phys.*;

public class OrbProbe {
    static { SharedConstants.tryDetectVersion(); Bootstrap.bootStrap(); }

    static final Map<BlockPos, BlockState> WORLD = new HashMap<>();
    static final Map<Integer, BlockState> GROUND = new HashMap<>();
    static final List<ServerPlayer> PLAYERS = new ArrayList<>();
    static final RandomSource DICE = RandomSource.create(1);
    static final WorldBorder BORDER = new WorldBorder();
    static final GameRules RULES = new GameRules(FeatureFlags.DEFAULT_FLAGS);
    static final EnvironmentAttributeSystem ATTRIBUTES = EnvironmentAttributeSystem.builder().build();
    static sun.misc.Unsafe unsafe;
    static RegistryAccess access;
    static DamageSources damage;
    static Holder<DimensionType> dimension;
    static MinecraftServer server;
    static Section section;
    static Chunk chunk;
    static Space level;

    static class Section extends LevelChunkSection {
        Section() { super((PalettedContainerFactory) null); }
        @Override public boolean hasFluid() { return true; }
        @Override public boolean hasOnlyAir() { return false; }
    }

    static class Chunk extends LevelChunk {
        Chunk() { super(null, null); }
        @Override public LevelChunkSection getSection(int index) { return section; }
        @Override public LevelChunkSection[] getSections() {
            LevelChunkSection[] all = new LevelChunkSection[24];
            Arrays.fill(all, section);
            return all;
        }
        @Override public BlockState getBlockState(BlockPos at) { return level.getBlockState(at); }
        @Override public FluidState getFluidState(BlockPos at) { return level.getFluidState(at); }
        @Override public int getMinY() { return -64; }
        @Override public int getHeight() { return 384; }
    }

    static class Space extends ServerLevel {
        Space() { super(null, null, null, null, null, null, false, 0L, null, false); }
        @Override public RegistryAccess registryAccess() { return access; }
        @Override public DamageSources damageSources() { return damage; }
        @Override public int getNextEntityId() { return 1; }
        @Override public BlockState getBlockState(BlockPos at) {
            BlockState placed = WORLD.get(at);
            return placed != null ? placed : GROUND.getOrDefault(at.getY(), Blocks.AIR.defaultBlockState());
        }
        @Override public FluidState getFluidState(BlockPos at) { return getBlockState(at).getFluidState(); }
        @Override public BlockGetter getChunkForCollisions(int x, int z) { return this; }
        @Override public ChunkAccess getChunk(int x, int z, ChunkStatus status, boolean load) { return chunk; }
        @Override public LevelChunk getChunk(int x, int z) { return chunk; }
        @Override public WorldBorder getWorldBorder() { return BORDER; }
        @Override public boolean isClientSide() { return false; }
        @Override public RandomSource getRandom() { return DICE; }
        @Override public boolean isLoaded(BlockPos at) { return true; }
        @Override public boolean hasChunk(int x, int z) { return true; }
        @Override public List<ServerPlayer> players() { return PLAYERS; }
        @Override public MinecraftServer getServer() { return server; }
        @Override public FeatureFlagSet enabledFeatures() { return FeatureFlags.DEFAULT_FLAGS; }
        @Override public void gameEvent(Holder<GameEvent> event, Vec3 at, GameEvent.Context context) {}
        @Override public void playSeededSound(Entity from, double x, double y, double z, Holder<SoundEvent> sound,
                SoundSource source, float volume, float pitch, long seed) {}
        @Override public void playSeededSound(Entity from, Entity at, Holder<SoundEvent> sound,
                SoundSource source, float volume, float pitch, long seed) {}
        @Override public long getGameTime() { return 0; }
        @Override public boolean isRaining() { return false; }
        @Override public boolean isRainingAt(BlockPos at) { return false; }
        @Override public EnvironmentAttributeSystem environmentAttributes() { return ATTRIBUTES; }
        @Override public GameRules getGameRules() { return RULES; }
        @Override public void broadcastEntityEvent(Entity entity, byte event) {}
        @Override public Holder<DimensionType> dimensionTypeRegistration() { return dimension; }
        @Override public DimensionType dimensionType() { return dimension.value(); }
        @Override public <T extends Entity> List<T> getEntities(EntityTypeTest<Entity, T> type, AABB box,
                Predicate<? super T> filter) { return new ArrayList<>(); }
        @Override public List<Entity> getEntities(Entity except, AABB box, Predicate<? super Entity> filter) {
            return new ArrayList<>();
        }
        @Override public int getMinY() { return -64; }
        @Override public int getHeight() { return 384; }
    }

    static class Follower extends ServerPlayer {
        Follower() { super(null, null, null, null); }
        @Override public ServerLevel level() { return level; }
        @Override public boolean isSpectator() { return false; }
        @Override public boolean isDeadOrDying() { return false; }
        @Override public boolean isAlive() { return true; }
    }

    static class Steady extends SingleThreadedRandomSource {
        final float value;
        Steady(float value) { super(0); this.value = value; }
        @Override public float nextFloat() { return value; }
    }

    static Field field(Class<?> owner, String name) throws Exception {
        Field found = owner.getDeclaredField(name);
        found.setAccessible(true);
        return found;
    }

    static void put(Object target, Class<?> owner, String name, Object value) throws Exception {
        long at = unsafe.objectFieldOffset(owner.getDeclaredField(name));
        if (value instanceof Double number) unsafe.putDouble(target, at, number);
        else if (value instanceof Float number) unsafe.putFloat(target, at, number);
        else unsafe.putObject(target, at, value);
    }

    @SuppressWarnings("unchecked")
    static <T> T bare(Class<T> type) throws Exception { return (T) unsafe.allocateInstance(type); }

    static <T> MappedRegistry<T> copy(ResourceKey<Registry<T>> key, HolderLookup.Provider from) {
        MappedRegistry<T> made = new MappedRegistry<>(key, Lifecycle.stable());
        from.lookupOrThrow(key).listElements()
                .forEach(holder -> made.register(holder.key(), holder.value(), RegistrationInfo.BUILT_IN));
        return made;
    }

    static void prepare() throws Exception {
        PackRepository packs = ServerPacksSource.createVanillaTrustedRepository();
        packs.reload();
        packs.setSelected(List.of("vanilla"));
        MultiPackResourceManager resources =
                new MultiPackResourceManager(PackType.SERVER_DATA, packs.openAllSelected());
        TagLoader.loadTagsForExistingRegistries(resources,
                RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY)).forEach(tags -> tags.apply());
        HolderLookup.Provider lookup = VanillaRegistries.createWorldLookup();
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(lookup).forEach(pending -> pending.apply());
        unsafe = (sun.misc.Unsafe) field(sun.misc.Unsafe.class, "theUnsafe").get(null);
        dimension = lookup.lookupOrThrow(Registries.DIMENSION_TYPE).getOrThrow(BuiltinDimensionTypes.OVERWORLD);
        section = bare(Section.class);
        chunk = bare(Chunk.class);
        level = bare(Space.class);
        put(level, Level.class, "random", DICE);
        put(level, Level.class, "soundSeedGenerator", RandomSource.create(2));
        put(level, ServerLevel.class, "players", PLAYERS);
        put(chunk, ChunkAccess.class, "sections", chunk.getSections());
        MappedRegistry<DamageType> types = copy(Registries.DAMAGE_TYPE, lookup);
        var enchantments = copy(Registries.ENCHANTMENT, lookup);
        List<Registry<?>> all = new ArrayList<>();
        BuiltInRegistries.REGISTRY.forEach(all::add);
        all.add(types);
        all.add(enchantments);
        access = new RegistryAccess.ImmutableRegistryAccess(all);
        types.freeze();
        enchantments.freeze();
        TagLoader.loadTagsForExistingRegistries(resources,
                new RegistryAccess.ImmutableRegistryAccess(List.of(types, enchantments))).forEach(tags -> tags.apply());
        damage = new DamageSources(access);
        server = bare(net.minecraft.gametest.framework.GameTestServer.class);
        put(server, MinecraftServer.class, "debugSubscribers", new ServerDebugSubscribers(server));
    }

    static double[] numbers(JsonElement from) {
        JsonArray list = from.getAsJsonArray();
        double[] all = new double[list.size()];
        for (int i = 0; i < all.length; i++) all[i] = list.get(i).getAsDouble();
        return all;
    }

    static void build(JsonArray ground, JsonArray blocks) {
        WORLD.clear();
        GROUND.clear();
        for (JsonElement layer : ground) {
            double[] row = numbers(layer);
            GROUND.put((int) row[0], Block.stateById((int) row[1]));
        }
        for (JsonElement box : blocks) {
            double[] b = numbers(box);
            for (int x = (int) b[0]; x <= b[3]; x++)
                for (int y = (int) b[1]; y <= b[4]; y++)
                    for (int z = (int) b[2]; z <= b[5]; z++)
                        WORLD.put(new BlockPos(x, y, z), Block.stateById((int) b[6]));
        }
    }

    static void follow(double[] at) throws Exception {
        Follower player = bare(Follower.class);
        put(player, Entity.class, "position", new Vec3(at[0], at[1], at[2]));
        put(player, Entity.class, "blockPosition", BlockPos.containing(at[0], at[1], at[2]));
        put(player, Entity.class, "eyeHeight", (float) at[3]);
        put(player, Entity.class, "level", level);
        put(player, Entity.class, "type", EntityTypes.PLAYER);
        PLAYERS.add(player);
    }

    static <T extends Entity> T launch(T entity, int id, JsonObject from) {
        double[] pos = numbers(from.get("pos"));
        double[] speed = numbers(from.get("velocity"));
        entity.setId(id);
        entity.setPos(pos[0], pos[1], pos[2]);
        entity.setDeltaMovement(new Vec3(speed[0], speed[1], speed[2]));
        return entity;
    }

    static double[] now(Entity entity) {
        Vec3 at = entity.position();
        Vec3 speed = entity.getDeltaMovement();
        return new double[] {at.x, at.y, at.z, speed.x, speed.y, speed.z};
    }

    static double itemGap(JsonObject from, int phase) {
        ItemEntity item = launch(new ItemEntity(level, 0, 0, 0, new ItemStack(Items.STONE)), 100 + phase, from);
        double worst = 0;
        int tick = 0;
        for (JsonElement row : from.getAsJsonArray("ticks")) {
            JsonArray want = row.getAsJsonArray();
            for (; tick < want.get(0).getAsInt(); tick++) {
                item.tickCount++;
                item.tick();
            }
            double[] got = now(item);
            for (int i = 0; i < 6; i++) worst = Math.max(worst, Math.abs(got[i] - want.get(i + 1).getAsDouble()));
            if (item.onGround() != want.get(7).getAsBoolean()) worst = Math.max(worst, 1);
        }
        return worst;
    }

    static JsonObject orbCase(JsonObject from) throws Exception {
        PLAYERS.clear();
        if (from.has("player")) follow(numbers(from.get("player")));
        ExperienceOrb orb = launch(new ExperienceOrb(level, 0, 0, 0, 1), 200, from);
        float dice = from.has("random") ? from.get("random").getAsFloat() : 0;
        put(orb, Entity.class, "random", new Steady(dice));
        JsonArray ticks = new JsonArray();
        JsonObject made = new JsonObject();
        for (String key : new String[] {"name", "blocks", "pos", "velocity", "player", "random"})
            if (from.has(key)) made.add(key, from.get(key));
        for (int tick = 1; tick <= 120; tick++) {
            orb.tickCount++;
            orb.tick();
            if (orb.isRemoved()) {
                made.addProperty("removed", tick);
                break;
            }
            if (tick > 45 && tick % 5 != 0) continue;
            JsonArray row = new JsonArray();
            row.add(tick);
            for (double value : now(orb)) row.add(value);
            row.add(orb.onGround());
            ticks.add(row);
        }
        made.add("ticks", ticks);
        return made;
    }

    public static void main(String[] args) throws Exception {
        prepare();
        JsonObject items = JsonParser.parseString(Files.readString(Path.of(args[0]))).getAsJsonObject();
        JsonObject extra = JsonParser.parseString(Files.readString(Path.of(args[1]))).getAsJsonObject();
        JsonArray ground = items.getAsJsonArray("ground");
        JsonArray cases = new JsonArray();
        int same = 0;
        for (JsonElement element : items.getAsJsonArray("cases")) {
            JsonObject from = element.getAsJsonObject();
            build(ground, from.getAsJsonArray("blocks"));
            double best = Double.MAX_VALUE;
            PLAYERS.clear();
            for (int phase = 0; phase < 4; phase++) best = Math.min(best, itemGap(from, phase));
            if (best <= 1e-12) same++;
            else System.out.println("objet " + from.get("name") + " ecart " + best);
            cases.add(orbCase(from));
        }
        for (JsonElement element : extra.getAsJsonArray("cases")) {
            JsonObject from = element.getAsJsonObject();
            build(ground, from.getAsJsonArray("blocks"));
            cases.add(orbCase(from));
        }
        JsonObject out = new JsonObject();
        out.add("ground", ground);
        out.add("cases", cases);
        Files.writeString(Path.of(args[2]), out.toString());
        System.out.println("objets identiques au serveur officiel : " + same + "/" + items.getAsJsonArray("cases").size());
        System.out.println("orbes : " + cases.size() + " cas");
        System.exit(0);
    }
}
