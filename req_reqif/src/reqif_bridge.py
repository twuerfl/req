"""Bridge between req_engine (Rust, via PyO3) and the `reqif` Python package.

Exchanges only plain Python data with Rust:

    item = {"identifier": str, "type_name": str, "attributes": {long_name: str},
            "parents": [identifier of a parent SPEC-OBJECT, ...]}

Parent links are exchanged as SPEC-RELATIONs (source = child, target = parent)
whose SPEC-RELATION-TYPE has the LONG-NAME given as `relation_name`.

All mapping to requirement fields (ID, title, status, type) happens on the
Rust side (req_engine::adapter::reqif). Tested against reqif == 0.1.1.
"""

import os
import zipfile

from reqif.models.reqif_core_content import ReqIFCoreContent
from reqif.models.reqif_data_type import ReqIFDataTypeDefinitionString
from reqif.models.reqif_namespace_info import ReqIFNamespaceInfo
from reqif.models.reqif_req_if_content import ReqIFReqIFContent
from reqif.models.reqif_reqif_header import ReqIFReqIFHeader
from reqif.models.reqif_spec_hierarchy import ReqIFSpecHierarchy
from reqif.models.reqif_spec_object import ReqIFSpecObject, SpecObjectAttribute
from reqif.models.reqif_spec_object_type import (
    ReqIFSpecObjectType,
    SpecAttributeDefinition,
)
from reqif.models.reqif_spec_relation import ReqIFSpecRelation
from reqif.models.reqif_spec_relation_type import ReqIFSpecRelationType
from reqif.models.reqif_specification import ReqIFSpecification
from reqif.models.reqif_specification_type import ReqIFSpecificationType
from reqif.models.reqif_types import SpecObjectAttributeType
from reqif.object_lookup import ReqIFObjectLookup
from reqif.parser import ReqIFParser, ReqIFZParser
from reqif.reqif_bundle import ReqIFBundle
from reqif.unparser import ReqIFUnparser


# ── import ────────────────────────────────────────────────────────────────────


def _bundle_items(bundle, relation_name):
    content = bundle.core_content.req_if_content if bundle.core_content else None
    if content is None:
        return []

    attr_names = {}
    for spec_type in content.spec_types or []:
        for definition in getattr(spec_type, "attribute_definitions", None) or []:
            attr_names[definition.identifier] = definition.long_name or definition.identifier

    type_names = {
        spec_type.identifier: spec_type.long_name or spec_type.identifier
        for spec_type in content.spec_types or []
    }

    enum_names = {}
    for data_type in content.data_types or []:
        for value in getattr(data_type, "values", None) or []:
            enum_names[value.identifier] = value.long_name or value.key or value.identifier

    items = []
    for obj in content.spec_objects or []:
        attributes = {}
        for attr in obj.attributes:
            name = attr_names.get(attr.definition_ref, attr.definition_ref)
            if attr.attribute_type == SpecObjectAttributeType.XHTML:
                value = attr.value_stripped_xhtml or attr.value
            elif attr.attribute_type == SpecObjectAttributeType.ENUMERATION:
                refs = attr.value if isinstance(attr.value, list) else [attr.value]
                value = ", ".join(enum_names.get(r, r) for r in refs)
            else:
                value = attr.value
            attributes[name] = "" if value is None else str(value)
        items.append(
            {
                "identifier": obj.identifier,
                "type_name": type_names.get(obj.spec_object_type, obj.spec_object_type),
                "attributes": attributes,
                "parents": [],
            }
        )

    if relation_name:
        by_id = {item["identifier"]: item for item in items}
        wanted = relation_name.casefold()
        for relation in content.spec_relations or []:
            name = type_names.get(relation.relation_type_ref, relation.relation_type_ref)
            child = by_id.get(relation.source)
            if child is not None and (name or "").casefold() == wanted:
                if relation.target not in child["parents"]:
                    child["parents"].append(relation.target)
    return items


def read(path, relation_name=None):
    """Return the spec objects of a .reqif or .reqifz file as plain dicts."""
    if os.path.splitext(path)[1].lower() == ".reqifz":
        zbundle = ReqIFZParser.parse(path)
        items = []
        for name in sorted(zbundle.reqif_bundles):
            items.extend(_bundle_items(zbundle.reqif_bundles[name], relation_name))
        return items
    return _bundle_items(ReqIFParser.parse(path), relation_name)


# ── export ────────────────────────────────────────────────────────────────────


# XML attribute-value normalisation turns raw newlines/tabs into spaces, and the
# reqif unparser only html-escapes values. Whitespace control characters are
# therefore routed through private-use placeholders and emitted as character
# references, which survive normalisation.
_WS_PLACEHOLDERS = {"\n": ("\ue000", "&#10;"), "\r": ("\ue001", "&#13;"), "\t": ("\ue002", "&#9;")}


def _protect_ws(value):
    for char, (placeholder, _) in _WS_PLACEHOLDERS.items():
        value = value.replace(char, placeholder)
    return value


def _restore_ws(xml):
    for placeholder, reference in _WS_PLACEHOLDERS.values():
        xml = xml.replace(placeholder, reference)
    return xml


def _xml_id(text):
    return "".join(c if c.isalnum() or c in "-_." else "_" for c in text)


class _IdRegistry:
    """Hands out XML IDs that are unique within one exported document.

    Sanitising names can map different inputs onto the same ID (e.g. "Sys Req"
    and "Sys_Req"); later claimants get a numeric suffix instead of silently
    overwriting the first definition.
    """

    def __init__(self, reserved=()):
        self._used = set(reserved)

    def claim(self, base):
        candidate, n = base, 2
        while candidate in self._used:
            candidate = f"{base}_{n}"
            n += 1
        self._used.add(candidate)
        return candidate


def _build_bundle(items, title, timestamp, relation_name=None):
    ids = _IdRegistry(
        [item["identifier"] for item in items]
        + ["_req_dt_string", "_req_spec_type", "_req_specification", "_req_header"]
    )
    datatype = ReqIFDataTypeDefinitionString(
        identifier="_req_dt_string",
        last_change=timestamp,
        long_name="String",
        max_length="1000000",
    )

    # One SPEC-OBJECT-TYPE per requirement type, with the union of attribute
    # names used by that type (in first-seen order for deterministic output).
    type_attrs = {}
    for item in items:
        names = type_attrs.setdefault(item["type_name"], [])
        for name in item["attributes"]:
            if name not in names:
                names.append(name)

    spec_types = []
    attr_ids = {}
    type_ids = {}
    for type_name, names in type_attrs.items():
        type_ids[type_name] = ids.claim(f"_req_sot_{_xml_id(type_name)}")
        definitions = []
        for name in names:
            attr_id = ids.claim(f"_req_ad_{_xml_id(type_name)}_{_xml_id(name)}")
            attr_ids[(type_name, name)] = attr_id
            definitions.append(
                SpecAttributeDefinition(
                    attribute_type=SpecObjectAttributeType.STRING,
                    identifier=attr_id,
                    datatype_definition=datatype.identifier,
                    last_change=timestamp,
                    long_name=name,
                )
            )
        spec_types.append(
            ReqIFSpecObjectType(
                identifier=type_ids[type_name],
                last_change=timestamp,
                long_name=type_name,
                attribute_definitions=definitions,
            )
        )
    specification_type = ReqIFSpecificationType(
        identifier="_req_spec_type",
        last_change=timestamp,
        long_name="Requirements Specification",
        is_self_closed=True,
    )
    spec_types.append(specification_type)

    spec_relations = []
    pairs = [(item["identifier"], p) for item in items for p in item.get("parents", [])]
    if relation_name and pairs:
        relation_type = ReqIFSpecRelationType(
            identifier=ids.claim("_req_rel_parent"),
            last_change=timestamp,
            long_name=relation_name,
            is_self_closed=True,
        )
        spec_types.append(relation_type)
        for child, parent in pairs:
            spec_relations.append(
                ReqIFSpecRelation(
                    identifier=ids.claim(f"_req_rel_{_xml_id(child)}_{_xml_id(parent)}"),
                    relation_type_ref=relation_type.identifier,
                    source=child,
                    target=parent,
                    last_change=timestamp,
                )
            )

    spec_objects = []
    hierarchy = []
    for item in items:
        type_name = item["type_name"]
        attributes = [
            SpecObjectAttribute(
                attribute_type=SpecObjectAttributeType.STRING,
                definition_ref=attr_ids[(type_name, name)],
                value=_protect_ws(value),
            )
            for name, value in item["attributes"].items()
        ]
        spec_objects.append(
            ReqIFSpecObject(
                identifier=item["identifier"],
                attributes=attributes,
                spec_object_type=type_ids[type_name],
                last_change=timestamp,
            )
        )
        hierarchy.append(
            ReqIFSpecHierarchy(
                identifier=ids.claim(f"_req_sh_{_xml_id(item['identifier'])}"),
                spec_object=item["identifier"],
                level=1,
                last_change=timestamp,
            )
        )

    specification = ReqIFSpecification(
        identifier="_req_specification",
        last_change=timestamp,
        long_name=title,
        specification_type=specification_type.identifier,
        children=hierarchy,
    )

    return ReqIFBundle(
        namespace_info=ReqIFNamespaceInfo.create_default(),
        req_if_header=ReqIFReqIFHeader(
            identifier="_req_header",
            creation_time=timestamp,
            req_if_tool_id="req",
            req_if_version="1.0",
            source_tool_id="req",
            title=title,
        ),
        core_content=ReqIFCoreContent(
            req_if_content=ReqIFReqIFContent(
                data_types=[datatype],
                spec_types=spec_types,
                spec_objects=spec_objects,
                spec_relations=spec_relations,
                specifications=[specification],
                spec_relation_groups=[],
            )
        ),
        tool_extensions_tag_exists=False,
        lookup=ReqIFObjectLookup.empty(),
        exceptions=[],
    )


def write(path, items, title, timestamp, relation_name=None):
    """Write plain-dict items to a .reqif (or zipped .reqifz) file."""
    bundle = _build_bundle(items, title, timestamp, relation_name)
    xml = _restore_ws(ReqIFUnparser.unparse(bundle))
    if os.path.splitext(path)[1].lower() == ".reqifz":
        inner = os.path.splitext(os.path.basename(path))[0] + ".reqif"
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr(inner, xml)
    else:
        with open(path, "w", encoding="UTF-8") as handle:
            handle.write(xml)
