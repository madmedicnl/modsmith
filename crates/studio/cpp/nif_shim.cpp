#include "ExtraData.hpp"
#include "Geometry.hpp"
#include "NifFile.hpp"
#include "Shaders.hpp"

#include <cstdio>
#include <cstring>
#include <new>
#include <vector>
#include <map>
#include <memory>
#include <string>
#include <cmath>

using namespace nifly;

extern "C" {

struct MsNif {
	NifFile file;
};

struct MsMesh {
	char name[128];
	float* positions;
	float* normals;
	float* uvs;
	uint32_t* indices;
	uint32_t vertex_count;
	uint32_t index_count;
	uint32_t uv_count;
};

static void ms_set_error(char* err, size_t err_len, const char* message) {
	if (err && err_len > 0) {
		std::snprintf(err, err_len, "%s", message);
	}
}

MsNif* ms_nif_load(const char* path, char* err, size_t err_len) {
	auto* handle = new (std::nothrow) MsNif();
	if (!handle) {
		ms_set_error(err, err_len, "out of memory");
		return nullptr;
	}
	int result = handle->file.Load(std::filesystem::path(path));
	if (result != 0 || !handle->file.IsValid()) {
		delete handle;
		ms_set_error(err, err_len, "nifly failed to load file");
		return nullptr;
	}
	return handle;
}

void ms_nif_free(MsNif* handle) {
	delete handle;
}

uint32_t ms_nif_shape_count(MsNif* handle) {
	return static_cast<uint32_t>(handle->file.GetShapes().size());
}

int ms_nif_shape_name(MsNif* handle, uint32_t index, char* out, size_t out_len) {
	auto shapes = handle->file.GetShapes();
	if (!handle || index >= shapes.size()) {
		return -1;
	}
	std::snprintf(out, out_len, "%s", shapes[index]->name.get().c_str());
	return 0;
}

int ms_nif_shape_mesh(MsNif* handle, uint32_t index, MsMesh* out, char* err, size_t err_len) {
	if (!handle || !out) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	std::memset(out, 0, sizeof(*out));
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	NiShape* shape = shapes[index];
	std::snprintf(out->name, sizeof(out->name), "%s", shape->name.get().c_str());

	auto* verts = handle->file.GetVertsForShape(shape);
	std::vector<Triangle> tris;
	if (!verts || verts->empty() || !shape->GetTriangles(tris) || tris.empty()) {
		ms_set_error(err, err_len, "shape has no renderable geometry");
		return -1;
	}
	const uint32_t vert_count = static_cast<uint32_t>(verts->size());
	out->positions = new (std::nothrow) float[vert_count * 3];
	out->normals = new (std::nothrow) float[vert_count * 3];
	out->indices = new (std::nothrow) uint32_t[tris.size() * 3];
	if (!out->positions || !out->normals || !out->indices) {
		delete[] out->positions;
		delete[] out->normals;
		delete[] out->indices;
		std::memset(out, 0, sizeof(*out));
		ms_set_error(err, err_len, "out of memory");
		return -1;
	}
	auto* uvs = handle->file.GetUvsForShape(shape);
	if (uvs && uvs->size() == vert_count) {
		out->uvs = new (std::nothrow) float[vert_count * 2];
		if (out->uvs) {
			for (uint32_t i = 0; i < vert_count; ++i) {
				const Vector2& uv = (*uvs)[i];
				out->uvs[i * 2 + 0] = uv.u;
				out->uvs[i * 2 + 1] = uv.v;
			}
			out->uv_count = vert_count;
		}
	}
	for (uint32_t i = 0; i < vert_count; ++i) {
		const Vector3& v = (*verts)[i];
		out->positions[i * 3 + 0] = v.x;
		out->positions[i * 3 + 1] = v.y;
		out->positions[i * 3 + 2] = v.z;
	}
	auto* normals = handle->file.GetNormalsForShape(shape);
	if (normals && normals->size() == vert_count) {
		for (uint32_t i = 0; i < vert_count; ++i) {
			const Vector3& n = (*normals)[i];
			out->normals[i * 3 + 0] = n.x;
			out->normals[i * 3 + 1] = n.y;
			out->normals[i * 3 + 2] = n.z;
		}
	} else {
		std::memset(out->normals, 0, sizeof(float) * vert_count * 3);
	}
	for (size_t t = 0; t < tris.size(); ++t) {
		out->indices[t * 3 + 0] = tris[t].p1;
		out->indices[t * 3 + 1] = tris[t].p2;
		out->indices[t * 3 + 2] = tris[t].p3;
	}
	out->vertex_count = vert_count;
	out->index_count = static_cast<uint32_t>(tris.size() * 3);
	return 0;
}

struct MsPrecombineSource {
	const char* path;
	const char* label;
	float translation[3];
	float rotation[9];
	float scale;
};

void ms_mesh_free(MsMesh* mesh) {
	if (!mesh) {
		return;
	}
	delete[] mesh->positions;
	delete[] mesh->normals;
	delete[] mesh->uvs;
	delete[] mesh->indices;
	std::memset(mesh, 0, sizeof(*mesh));
}


int ms_nif_set_shape_positions(MsNif* handle, uint32_t index, const float* xyz, uint32_t count, char* err, size_t err_len) {
	if (!handle || !xyz) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	std::vector<Vector3> verts(count);
	for (uint32_t i = 0; i < count; ++i) {
		verts[i] = Vector3(xyz[i * 3 + 0], xyz[i * 3 + 1], xyz[i * 3 + 2]);
	}
	handle->file.SetVertsForShape(shapes[index], verts);
	return 0;
}

int ms_nif_set_shape_normals(MsNif* handle, uint32_t index, const float* xyz, uint32_t count, char* err, size_t err_len) {
	if (!handle || !xyz) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	std::vector<Vector3> norms(count);
	for (uint32_t i = 0; i < count; ++i) {
		norms[i] = Vector3(xyz[i * 3 + 0], xyz[i * 3 + 1], xyz[i * 3 + 2]);
	}
	handle->file.SetNormalsForShape(shapes[index], norms);
	return 0;
}

int ms_nif_save(MsNif* handle, const char* path, char* err, size_t err_len) {
	if (!handle) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	int result = handle->file.Save(std::filesystem::path(path));
	if (result != 0) {
		ms_set_error(err, err_len, "nifly failed to save file");
		return -1;
	}
	return 0;
}


int ms_nif_retain_shapes(MsNif* handle, const char* const* names, uint32_t count, char* err, size_t err_len) {
	if (!handle) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	for (auto* shape : shapes) {
		std::string shapeName = shape->name.get();
		bool keep = false;
		for (uint32_t i = 0; i < count; ++i) {
			if (shapeName == names[i]) {
				keep = true;
				break;
			}
		}
		if (!keep) {
			handle->file.DeleteShape(shape);
		}
	}
	return 0;
}

int ms_nif_clone_shape_from(MsNif* dest, MsNif* src, const char* srcShapeName, const char* destShapeName, char* err, size_t err_len) {
	if (!dest || !src || !srcShapeName || !destShapeName) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto* srcShape = src->file.FindBlockByName<NiShape>(srcShapeName);
	if (!srcShape) {
		ms_set_error(err, err_len, "source shape not found");
		return -1;
	}
	auto* newShape = dest->file.CloneShape(srcShape, destShapeName, &src->file);
	if (!newShape) {
		ms_set_error(err, err_len, "CloneShape failed");
		return -1;
	}
	return 0;
}


int ms_nif_set_shape_uvs(MsNif* handle, uint32_t index, const float* uvs, uint32_t count, char* err, size_t err_len) {
	if (!handle || !uvs) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	std::vector<Vector2> values(count);
	for (uint32_t i = 0; i < count; ++i) {
		values[i] = Vector2(uvs[i * 2 + 0], uvs[i * 2 + 1]);
	}
	handle->file.SetUvsForShape(shapes[index], values);
	return 0;
}

int ms_nif_get_shape_textures(MsNif* handle, uint32_t index, char* out, size_t out_len) {
	if (!handle || !out || out_len == 0) {
		return -1;
	}
	out[0] = '\0';
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		return -1;
	}
	NiShader* shader = handle->file.GetShader(shapes[index]);
	if (!shader || !shader->HasTextureSet()) {
		return 0;
	}
	auto textureSet = handle->file.GetHeader().GetBlock(shader->TextureSetRef());
	if (!textureSet) {
		return 0;
	}
	size_t used = 0;
	for (auto& texture : textureSet->textures) {
		const std::string& path = texture.get();
		if (path.empty()) {
			continue;
		}
		size_t need = path.size() + 1;
		if (used + need >= out_len) {
			break;
		}
		std::memcpy(out + used, path.c_str(), path.size());
		used += path.size();
		out[used++] = '\n';
	}
	out[used] = '\0';
	return 0;
}

int ms_nif_get_shape_material(MsNif* handle, uint32_t index, char* out, size_t out_len, char* err, size_t err_len) {
	if (!handle || !out || out_len == 0) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	out[0] = '\0';
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	NiShader* shader = handle->file.GetShader(shapes[index]);
	if (!shader) {
		return 0;
	}
	std::string material = shader->GetWetMaterialName();
	std::snprintf(out, out_len, "%s", material.c_str());
	return 0;
}

int ms_nif_set_shape_material(MsNif* handle, uint32_t index, const char* material, char* err, size_t err_len) {
	if (!handle || !material) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	NiShader* shader = handle->file.GetShader(shapes[index]);
	if (!shader) {
		ms_set_error(err, err_len, "shape has no shader property");
		return -1;
	}
	auto* lighting = dynamic_cast<BSLightingShaderProperty*>(shader);
	if (!lighting) {
		ms_set_error(err, err_len, "shape shader is not BSLightingShaderProperty");
		return -1;
	}
	lighting->rootMaterialName.get() = material;
	return 0;
}

int ms_nif_set_bodytri(MsNif* handle, const char* tri_path, int to_root, char* err, size_t err_len) {
	if (!handle || !tri_path) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto& hdr = handle->file.GetHeader();
	std::vector<uint32_t> obsolete;
	for (uint32_t id = 0; id < hdr.GetNumBlocks(); ++id) {
		auto stringExtraData = hdr.GetBlock<NiStringExtraData>(id);
		if (stringExtraData && stringExtraData->name.get() == "BODYTRI") {
			obsolete.push_back(id);
		}
	}
	for (auto it = obsolete.rbegin(); it != obsolete.rend(); ++it) {
		hdr.DeleteBlock(*it);
	}
	NiAVObject* target = nullptr;
	if (to_root) {
		target = handle->file.GetRootNode();
	} else {
		for (auto& shape : handle->file.GetShapes()) {
			if (shape->GetNumVertices() > 0) {
				target = shape;
				break;
			}
		}
	}
	if (!target) {
		return 0;
	}
	auto extra = std::make_unique<NiStringExtraData>();
	extra->name.get() = "BODYTRI";
	extra->stringData.get() = tri_path;
	handle->file.AssignExtraData(target, std::move(extra));
	return 0;
}

int ms_nif_set_dynamic_all(MsNif* handle) {
	if (!handle) {
		return -1;
	}
	for (auto& shape : handle->file.GetShapes()) {
		handle->file.SetShapeDynamic(shape->name.get());
	}
	return 0;
}


int ms_nif_delete_verts(MsNif* handle, uint32_t index, const uint16_t* indices, uint32_t count, char* err, size_t err_len) {
	if (!handle || (!indices && count > 0)) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	std::vector<uint16_t> values(indices, indices + count);
	handle->file.DeleteVertsForShape(shapes[index], values);
	handle->file.UpdateSkinPartitions(shapes[index]);
	return 0;
}


int ms_nif_shape_bones(MsNif* handle, uint32_t index, char* out, size_t out_len) {
	if (!handle || !out || out_len == 0) {
		return -1;
	}
	out[0] = '\0';
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		return -1;
	}
	std::vector<std::string> bones;
	handle->file.GetShapeBoneList(shapes[index], bones);
	size_t used = 0;
	for (auto& bone : bones) {
		size_t need = bone.size() + 1;
		if (used + need >= out_len) {
			break;
		}
		std::memcpy(out + used, bone.c_str(), bone.size());
		used += bone.size();
		out[used++] = '\n';
	}
	out[used] = '\0';
	return 0;
}

int ms_nif_get_vert_weights(MsNif* handle, uint32_t index, uint8_t* outBones, float* outWeights, uint32_t maxVertices, uint32_t* outCount) {
	if (!handle || !outBones || !outWeights || !outCount) {
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		return -1;
	}
	auto* triShape = dynamic_cast<BSTriShape*>(shapes[index]);
	if (!triShape) {
		return -2;
	}
	uint32_t count = static_cast<uint32_t>(triShape->vertData.size());
	if (count > maxVertices) {
		count = maxVertices;
	}
	for (uint32_t v = 0; v < count; ++v) {
		auto& data = triShape->vertData[v];
		for (int k = 0; k < 4; ++k) {
			outBones[v * 4 + k] = data.weightBones[k];
			outWeights[v * 4 + k] = data.weights[k];
		}
	}
	*outCount = count;
	return 0;
}

int ms_nif_set_vert_weights_batch(MsNif* handle, uint32_t index, const uint16_t* verts, const uint8_t* bones4, const float* weights4, uint32_t count, char* err, size_t err_len) {
	if (!handle || !verts || !bones4 || !weights4) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	auto shapes = handle->file.GetShapes();
	if (index >= shapes.size()) {
		ms_set_error(err, err_len, "shape index out of range");
		return -1;
	}
	std::string shapeName = shapes[index]->name.get();
	for (uint32_t i = 0; i < count; ++i) {
		std::vector<uint8_t> boneIds;
		std::vector<float> weights;
		for (int k = 0; k < 4; ++k) {
			float w = weights4[i * 4 + k];
			if (w > 0.0f) {
				boneIds.push_back(bones4[i * 4 + k]);
				weights.push_back(w);
			}
		}
		handle->file.SetShapeVertWeights(shapeName, verts[i], boneIds, weights);
	}
	return 0;
}


int ms_nif_build_inline_precombine(const char* out_path,
                                   const char* root_name,
                                   const MsPrecombineSource* sources,
                                   uint32_t count,
                                   uint32_t* out_shapes,
                                   uint32_t* out_skipped,
                                   char* err,
                                   size_t err_len) {
	if (!out_path || !root_name || (!sources && count > 0)) {
		ms_set_error(err, err_len, "invalid argument");
		return -1;
	}
	NifFile dest;
	dest.Create(NiVersion::getFO4());
	auto* root = dest.GetRootNode();
	if (root) {
		root->name.get() = root_name;
	}
	std::map<std::string, std::unique_ptr<NifFile>> cache;
	uint32_t built_shapes = 0;
	uint32_t skipped = 0;
	for (uint32_t si = 0; si < count; ++si) {
		const MsPrecombineSource& entry = sources[si];
		if (!entry.path || !entry.label) {
			skipped++;
			continue;
		}
		std::string path_key(entry.path);
		auto it = cache.find(path_key);
		if (it == cache.end()) {
			auto loaded = std::make_unique<NifFile>();
			int rc = loaded->Load(std::filesystem::path(entry.path));
			if (rc != 0 || !loaded->IsValid()) {
				char msg[256];
				std::snprintf(msg, sizeof(msg), "failed to load source NIF: %s", entry.path);
				ms_set_error(err, err_len, msg);
				return -2;
			}
			it = cache.emplace(path_key, std::move(loaded)).first;
		}
		NifFile& src = *it->second;
		MatTransform refr;
		refr.translation = Vector3(entry.translation[0], entry.translation[1], entry.translation[2]);
		refr.rotation = Matrix3(entry.rotation[0], entry.rotation[1], entry.rotation[2],
		                        entry.rotation[3], entry.rotation[4], entry.rotation[5],
		                        entry.rotation[6], entry.rotation[7], entry.rotation[8]);
		refr.scale = entry.scale;
		auto shapes = src.GetShapes();
		for (uint32_t shi = 0; shi < shapes.size(); ++shi) {
			NiShape* shape = shapes[shi];
			auto* bsShape = dynamic_cast<BSTriShape*>(shape);
			if (!bsShape) {
				skipped++;
				continue;
			}
			if (shape->IsSkinned()) {
				skipped++;
				continue;
			}
			std::string srcName = shape->name.get();
			if (srcName.find("VisibilityEditorMarker") != std::string::npos ||
			    srcName.find("EditorMarker") != std::string::npos ||
			    srcName.find("CollisionMarker") != std::string::npos) {
				skipped++;
				continue;
			}
			const auto* verts = src.GetVertsForShape(shape);
			std::vector<Triangle> tris;
			if (!verts || verts->empty() || !shape->GetTriangles(tris) || tris.empty()) {
				skipped++;
				continue;
			}
			MatTransform srcGlobal = shape->GetTransformToParent();
			NiNode* parent = src.GetParentNode(shape);
			while (parent) {
				srcGlobal = parent->GetTransformToParent().ComposeTransforms(srcGlobal);
				parent = src.GetParentNode(parent);
			}
			MatTransform world = refr.ComposeTransforms(srcGlobal);
			std::string destName = std::string(entry.label) + "_" + std::to_string(shi);
			NiShape* destShape = dest.CloneShape(shape, destName, &src);
			if (!destShape) {
				ms_set_error(err, err_len, "CloneShape failed");
				return -3;
			}
			if (auto* destBs = dynamic_cast<BSTriShape*>(destShape)) {
				// World-baked vertices have large coordinates; full precision is required
				// to avoid half-float quantization (degenerate triangles / misplaced walls).
				destBs->SetFullPrecision(true);
			}
			destShape->SetTransformToParent(MatTransform());
			destShape->collisionRef.Clear();
			if (auto* skinInst = destShape->SkinInstanceRef()) {
				skinInst->Clear();
			}
			destShape->controllerRef.Clear();
			destShape->extraDataRefs.Clear();
			std::vector<Vector3> worldVerts;
			worldVerts.reserve(verts->size());
			for (const auto& v : *verts) {
				worldVerts.push_back(world.ApplyTransform(v));
			}
			dest.SetVertsForShape(destShape, worldVerts);
			const auto* normals = src.GetNormalsForShape(shape);
			if (normals && normals->size() == verts->size()) {
				std::vector<Vector3> worldNorms;
				worldNorms.reserve(normals->size());
				for (const auto& n : *normals) {
					Vector3 wn = world.ApplyTransformToDir(n);
					if (std::fabs(wn.x) + std::fabs(wn.y) + std::fabs(wn.z) > 1e-12f) {
						wn.Normalize();
					} else {
						wn = Vector3(0.0f, 0.0f, 1.0f);
					}
					worldNorms.push_back(wn);
				}
				dest.SetNormalsForShape(destShape, worldNorms);
			}
			const auto* uvs = src.GetUvsForShape(shape);
			if (uvs && uvs->size() == verts->size()) {
				dest.SetUvsForShape(destShape, *uvs);
			}
			if (auto* destBs = dynamic_cast<BSTriShape*>(destShape)) {
				destBs->CalcTangentSpace();
				destBs->UpdateBounds();
			}
			built_shapes++;
		}
	}
	dest.Optimize();
	int save_rc = dest.Save(std::filesystem::path(out_path));
	if (save_rc != 0) {
		ms_set_error(err, err_len, "nifly failed to save generated precombine NIF");
		return -4;
	}
	if (out_shapes) *out_shapes = built_shapes;
	if (out_skipped) *out_skipped = skipped;
	return 0;
}


} // extern "C"
