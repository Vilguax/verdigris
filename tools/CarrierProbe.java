import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.mojang.serialization.DynamicOps;
import com.mojang.serialization.JsonOps;
import io.netty.buffer.ByteBufUtil;
import io.netty.buffer.Unpooled;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.concurrent.ForkJoinPool;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.LayeredRegistryAccess;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.component.DataComponentPatch;
import net.minecraft.core.component.DataComponents;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtIo;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.ReloadableServerRegistries;
import net.minecraft.server.ReloadableServerResources;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.util.RandomSource;
import net.minecraft.world.RandomSequences;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.flag.FeatureFlagSet;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.Items;
import net.minecraft.world.item.enchantment.Enchantments;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.EntityBlock;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.gameevent.GameEvent;
import net.minecraft.world.level.gamerules.GameRules;
import net.minecraft.world.level.levelgen.WorldGenSettings;
import net.minecraft.world.level.levelgen.WorldOptions;
import net.minecraft.world.level.storage.loot.LootParams;
import net.minecraft.world.level.storage.loot.parameters.LootContextParams;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.Vec3;

public class CarrierProbe {
    static final BlockPos POS = new BlockPos(0, 0, 0);
    static final Set<String> KINDS = Set.of(
        "banner", "barrel", "beacon", "beehive", "blast_furnace", "brewing_stand", "chest", "copper_golem_statue",
        "crafter", "decorated_pot", "dispenser", "dropper", "enchanting_table", "furnace", "hopper", "shulker_box",
        "skull", "smoker", "trapped_chest");
    static final String CONTENT = "\"container\":[{\"slot\":0,\"item\":{\"id\":\"stone\",\"count\":5}},"
        + "{\"slot\":2,\"item\":{\"id\":\"diamond_pickaxe\",\"components\":{\"damage\":7}}},"
        + "{\"slot\":30,\"item\":{\"id\":\"dirt\"}}]";
    static final String BEE = "{\"entity_data\":{\"id\":\"bee\",\"Health\":6.0},\"ticks_in_hive\":12,\"min_ticks_in_hive\":600}";
    static final String EVERYTHING = "{\"custom_name\":\"Nom\",\"item_name\":\"Objet\",\"lore\":[\"ligne\"],\"rarity\":\"epic\","
        + "\"tooltip_display\":{\"hidden_components\":[\"lore\"]},\"lock\":{\"items\":\"stick\"},"
        + "\"banner_patterns\":[{\"pattern\":\"creeper\",\"color\":\"red\"},{\"pattern\":\"border\",\"color\":\"blue\"}],"
        + "\"base_color\":\"lime\",\"pot_decorations\":{\"front\":\"angler_pottery_sherd\",\"left\":\"archer_pottery_sherd\"},"
        + CONTENT + ",\"bees\":[" + BEE + "],\"profile\":{\"name\":\"Tete\",\"id\":[1,2,3,4],"
        + "\"properties\":[{\"name\":\"textures\",\"value\":\"QUJD\"}]},\"note_block_sound\":\"entity.pig.ambient\","
        + "\"custom_data\":{\"cle\":1},\"block_state\":{\"honey_level\":\"3\",\"copper_golem_pose\":\"running\",\"facing\":\"west\"}}";
    static final Map<String, String> CASES = new LinkedHashMap<>();

    static {
        CASES.put("tout", EVERYTHING);
        CASES.put("rien", "{}");
        CASES.put("nom", "{\"custom_name\":{\"text\":\"Nom\",\"color\":\"red\"}}");
        CASES.put("contenu", "{" + CONTENT + "}");
        StringBuilder full = new StringBuilder();
        for (int slot = 0; slot < 40; slot++) {
            full.append(slot == 0 ? "" : ",").append("{\"slot\":").append(slot)
                .append(",\"item\":{\"id\":\"stone\",\"count\":").append(slot + 1).append("}}");
        }
        CASES.put("plein", "{\"container\":[" + full + "]}");
        CASES.put("vide", "{\"container\":[],\"custom_name\":\"Nom\"}");
        CASES.put("verrou", "{\"lock\":{\"items\":\"stick\"}}");
        CASES.put("abeilles", "{\"bees\":[" + BEE + "," + BEE + "]}");
        CASES.put("miel", "{\"block_state\":{\"honey_level\":\"3\"}}");
        CASES.put("etat faux", "{\"block_state\":{\"honey_level\":\"9\",\"inconnu\":\"x\"}}");
        CASES.put("etat large", "{\"block_state\":{\"facing\":\"west\",\"rotation\":\"7\",\"cracked\":\"true\"}}");
        CASES.put("tete", "{\"profile\":\"Alice\"}");
        CASES.put("tessons", "{\"pot_decorations\":{\"front\":\"angler_pottery_sherd\"},\"block_state\":{\"cracked\":\"true\"}}");
        CASES.put("donnees", "{\"block_entity_data\":{\"id\":\"chest\",\"CustomName\":\"Donnee\"}}");
    }

    static sun.misc.Unsafe unsafe;
    static RegistryAccess.Frozen registries;
    static DynamicOps<com.google.gson.JsonElement> json;
    static MinecraftServer server;
    static BlockEntity entity;
    static Scene scene;
    static final List<Entity> SPAWNED = new ArrayList<>();
    static final RandomSource RANDOM = RandomSource.create(26);
    static GameRules rules;

    static class Scene extends ServerLevel {
        Scene() {
            super(null, null, null, null, null, null, false, 0L, null, false);
        }

        @Override public MinecraftServer getServer() { return server; }
        @Override public RegistryAccess registryAccess() { return registries; }
        @Override public BlockEntity getBlockEntity(BlockPos pos) { return entity; }
        @Override public GameRules getGameRules() { return rules; }
        @Override public RandomSource getRandom() { return RANDOM; }
        @Override public FeatureFlagSet enabledFeatures() { return FeatureFlags.DEFAULT_FLAGS; }
        @Override public int getMinY() { return -64; }
        @Override public int getHeight() { return 384; }
        @Override public long getSeed() { return 0; }
        @Override public int getNextEntityId() { return SPAWNED.size() + 1; }
        @Override public boolean addFreshEntity(Entity spawned) { return SPAWNED.add(spawned); }
        @Override public void levelEvent(Entity source, int event, BlockPos pos, int data) { }
        @Override public void gameEvent(Holder<GameEvent> event, Vec3 at, GameEvent.Context context) { }
        @Override public void blockEntityChanged(BlockPos pos) { }
        @Override public List<Entity> getEntities(Entity self, AABB area, java.util.function.Predicate<? super Entity> filter) {
            return List.of();
        }
        @Override public <T extends Entity> List<T> getEntities(
            net.minecraft.world.level.entity.EntityTypeTest<Entity, T> type, AABB area,
            java.util.function.Predicate<? super T> filter) {
            return List.of();
        }
    }

    static class Breaker extends ServerPlayer {
        Breaker() {
            super(null, null, null, null);
        }

        @Override public ServerLevel level() { return scene; }
        @Override public ItemStack getItemBySlot(EquipmentSlot slot) { return ItemStack.EMPTY; }
        @Override public boolean preventsBlockDrops() { return true; }
    }

    @SuppressWarnings("unchecked")
    static <T> T bare(Class<T> type) throws Exception {
        return (T) unsafe.allocateInstance(type);
    }

    static void set(Object target, Class<?> owner, String name, Object value) throws Exception {
        unsafe.putObject(target, unsafe.objectFieldOffset(owner.getDeclaredField(name)), value);
    }

    static RegistryAccess.Frozen registries() throws Exception {
        MultiPackResourceManager resources = new MultiPackResourceManager(
            PackType.SERVER_DATA, List.of(ServerPacksSource.createVanillaPackSource().fullResources()));
        LayeredRegistryAccess<RegistryLayer> layers = RegistryLayer.createRegistryAccess();
        RegistryAccess.Frozen builtIn = layers.getLayer(RegistryLayer.STATIC);
        List<Registry.PendingTags<?>> tags = TagLoader.loadTagsForExistingRegistries(resources, builtIn);
        List<HolderLookup.RegistryLookup<?>> lookups = TagLoader.buildUpdatedLookups(builtIn, tags);
        RegistryAccess.Frozen world = RegistryDataLoader.load(
            resources, lookups, RegistryDataLoader.WORLD_REGISTRIES, ForkJoinPool.commonPool()).get();
        tags.forEach(Registry.PendingTags::apply);
        return layers.replaceFrom(RegistryLayer.WORLD, world).compositeAccess();
    }

    static ItemStack stack(Item item, String components) {
        JsonObject described = new JsonObject();
        described.addProperty("id", BuiltInRegistries.ITEM.getKey(item).toString());
        described.add("components", JsonParser.parseString(components));
        return ItemStack.CODEC.parse(json, described).getOrThrow();
    }

    static String patch(DataComponentPatch patch) {
        RegistryFriendlyByteBuf out = new RegistryFriendlyByteBuf(Unpooled.buffer(), registries);
        DataComponentPatch.STREAM_CODEC.encode(out, patch);
        return HexFormat.of().formatHex(ByteBufUtil.getBytes(out));
    }

    static String describe(List<ItemStack> stacks) {
        TreeSet<String> names = new TreeSet<>();
        Map<String, Integer> counts = new LinkedHashMap<>();
        for (ItemStack stack : stacks) {
            String key = BuiltInRegistries.ITEM.getKey(stack.getItem()).getPath() + " " + patch(stack.getComponentsPatch());
            names.add(key);
            counts.merge(key, stack.getCount(), Integer::sum);
        }
        List<String> described = new ArrayList<>();
        for (String key : names) {
            described.add(counts.get(key) + " " + key);
        }
        return String.join(",", described);
    }

    static String broken(BlockState state, ItemStack tool) {
        return describe(state.getDrops(new LootParams.Builder((ServerLevel) entity.getLevel())
            .withParameter(LootContextParams.ORIGIN, Vec3.ZERO)
            .withParameter(LootContextParams.TOOL, tool)
            .withOptionalParameter(LootContextParams.BLOCK_ENTITY, entity)));
    }

    static String shown() throws Exception {
        if (entity.getUpdatePacket() == null) {
            return "-";
        }
        CompoundTag tag = entity.getUpdateTag(registries);
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        NbtIo.writeAnyTag(tag, new DataOutputStream(bytes));
        return HexFormat.of().formatHex(bytes.toByteArray());
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Field field = sun.misc.Unsafe.class.getDeclaredField("theUnsafe");
        field.setAccessible(true);
        unsafe = (sun.misc.Unsafe) field.get(null);
        registries = registries();
        rules = new GameRules(FeatureFlags.DEFAULT_FLAGS);
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(registries).forEach(pending -> pending.apply());
        json = registries.createSerializationContext(JsonOps.INSTANCE);
        server = bare(net.minecraft.gametest.framework.GameTestServer.class);
        ReloadableServerResources managers = bare(ReloadableServerResources.class);
        set(managers, ReloadableServerResources.class, "fullRegistryHolder",
            new ReloadableServerRegistries.Holder(VanillaRegistries.createReloadableLookup(registries)));
        Constructor<?> resources = Class.forName("net.minecraft.server.MinecraftServer$ReloadableResources")
            .getDeclaredConstructors()[0];
        resources.setAccessible(true);
        set(server, MinecraftServer.class, "resources", resources.newInstance(null, managers));
        set(server, MinecraftServer.class, "randomSequences", new RandomSequences());
        set(server, MinecraftServer.class, "worldGenSettings",
            new WorldGenSettings(new WorldOptions(0, true, false), null));
        scene = bare(Scene.class);
        set(scene, Level.class, "random", RANDOM);
        Breaker breaker = bare(Breaker.class);
        set(breaker, Entity.class, "bb", new AABB(0, 0, 0, 1, 2, 1));
        ItemStack silk = new ItemStack(Items.NETHERITE_PICKAXE);
        silk.enchant(registries.lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(Enchantments.SILK_TOUCH), 1);

        List<String> lines = new ArrayList<>();
        Set<String> detailed = new TreeSet<>();
        for (Block block : BuiltInRegistries.BLOCK) {
            if (!(block instanceof EntityBlock owner)) {
                continue;
            }
            BlockState original = block.defaultBlockState();
            BlockEntity sample = owner.newBlockEntity(POS, original);
            if (sample == null) {
                continue;
            }
            String kind = BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(sample.getType()).getPath();
            if (!KINDS.contains(kind)) {
                continue;
            }
            String name = BuiltInRegistries.BLOCK.getKey(block).getPath();
            boolean first = detailed.add(kind) || name.equals("beehive") || name.equals("player_head");
            for (Map.Entry<String, String> given : CASES.entrySet()) {
                if (!first && !given.getKey().equals("tout")) {
                    continue;
                }
                ItemStack from = stack(block.asItem(), given.getValue());
                BlockState state = from.getOrDefault(DataComponents.BLOCK_STATE,
                    net.minecraft.world.item.component.BlockItemStateProperties.EMPTY).apply(original);
                entity = owner.newBlockEntity(POS, state);
                entity.setLevel(scene);
                entity.applyComponentsFromItemStack(from);
                String client = shown();
                SPAWNED.clear();
                block.playerWillDestroy(scene, POS, state, breaker);
                List<ItemStack> kept = new ArrayList<>();
                for (Entity spawned : SPAWNED) {
                    kept.add(((ItemEntity) spawned).getItem());
                }
                SPAWNED.clear();
                String bare = broken(state, ItemStack.EMPTY);
                String careful = broken(state, silk);
                entity.preRemoveSideEffects(POS, state);
                List<ItemStack> spilled = new ArrayList<>();
                for (Entity spawned : SPAWNED) {
                    spilled.add(((ItemEntity) spawned).getItem());
                }
                lines.add(String.join("\t", name, kind, given.getKey(), String.valueOf(Block.getId(original)),
                    patch(from.getComponentsPatch()), String.valueOf(Block.getId(state)), bare, careful, describe(kept),
                    describe(spilled), client));
            }
        }
        Files.writeString(Path.of(args[0]), String.join("\n", lines) + "\n");
        System.exit(0);
    }
}
