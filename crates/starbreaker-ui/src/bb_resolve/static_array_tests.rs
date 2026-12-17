//! Tests for `stamp_static_array_lists` (WOR-2214): a WidgetList bound to an
//! authored `staticVariables` array carries its entries into the IR, resolved
//! under the canvas instance namespace, and the radar heading tape hands its
//! ring list's rotation + entries to the compositor.

#[cfg(test)]
mod tests {
    use crate::ui_ir::compile_ui_ir_from_scene;

    fn defaults() -> crate::defaults::DefaultValueRegistry {
        crate::defaults::DefaultValueRegistry::with_well_known_path_defaults()
    }

    /// WOR-2214: the radar heading tape hands the compositor its ring list's
    /// rotation (`orientation.z`) and the list's authored `staticVariables`
    /// entries, so the cardinal markers sit where the list items are.
    #[test]
    fn radar_heading_tape_carries_its_list_rotation_and_static_entries() {
        let canvas = serde_json::json!({
            "_RecordName_": "BuildingBlocks_Canvas.TestHeadings",
            "_RecordValue_": {
                "size": {"x": 100, "y": 100},
                "staticVariables": [{
                    "_Type_": "BuildingBlocks_StaticVariableArray",
                    "name": "Headings",
                    "value": {"_Type_": "BuildingBlocks_StaticArrayEntry", "structureVariables": [
                        {"_Type_": "BuildingBlocks_StaticArrayDataInteger", "name": "index", "values": [2, 1, 0, 3]}
                    ]}
                }],
                "scene": [
                    {
                        "_Pointer_": "ptr:1",
                        "_Type_": "BuildingBlocks_WidgetList",
                        "name": "Headings",
                        "isActive": true,
                        "arrayVariable": "Headings",
                        "orientation": {"_Type_": "Deg3", "x": -90.0, "y": 0.0, "z": 118.0}
                    },
                    {
                        "_Pointer_": "ptr:2",
                        "_Type_": "BuildingBlocks_DisplayWidget",
                        "name": "HeadingTape",
                        "isActive": true,
                        "rendererType": "Primitive",
                        "parent": "_PointsTo_:ptr:1",
                        "primitiveSettings": {
                            "primitiveMaterialPath": "Materials/UI/Starmap/ui_r_radarmapscreen_headingtape_simple.mtl",
                            "UVStart": {"x": -0.24, "y": 0.44},
                            "UVSize": {"x": 18.0, "y": 0.06}
                        },
                        "background": {"enable": true, "color": {"_Type_": "BuildingBlocks_ColorStyle", "color": "Base", "alpha": 0.3}}
                    },
                    {
                        "_Pointer_": "ptr:3",
                        "_Type_": "BuildingBlocks_DisplayWidget",
                        "name": "HeadingDegreeReadout",
                        "isActive": true,
                        "rendererType": "Primitive",
                        "parent": "_PointsTo_:ptr:1",
                        "alpha": 0.8,
                        "primitiveSettings": {
                            "primitiveMaterialPath": "Materials/UI/Starmap/ui_r_radarmapscreen_headingtape_simple.mtl",
                            "UVStart": {"x": 0.0, "y": 0.0},
                            "UVSize": {"x": 0.11111, "y": 0.06299}
                        },
                        "background": {"enable": true, "color": {"_Type_": "BuildingBlocks_ColorStyle", "color": "Base", "alpha": 0.5}}
                    }
                ],
                "operations": []
            }
        });

        // Resolved as the radar does: an instance under `~/MapNamespace~`, so the
        // static variable is renamed while the list's `arrayVariable` stays bare.
        let mut scene = crate::bb_scene::parse_bb_canvas(&canvas).expect("scene parse");
        crate::bb_resolve::namespace_child_scene_bindings(&mut scene, "~/MapNamespace~");
        crate::bb_resolve::stamp_static_array_lists(&mut scene, "~/MapNamespace~");
        let ir = compile_ui_ir_from_scene(
            &scene,
            None,
            "guid-headings",
            Some("BuildingBlocks_Canvas.TestHeadings"),
            (100, 100),
            &defaults(),
            None,
            None,
            &[],
            Vec::new(),
            Vec::new(),
            100,
        );

        let tape = crate::ir_compose::collect_radar_heading_tape(&ir.nodes).expect("heading tape");
        assert_eq!(tape.list_rotation_deg, 118.0);
        assert_eq!(tape.list_entries, &[2, 1, 0, 3]);
        // WOR-2267: a cardinal marker is a list item (the single-cell readout
        // Primitive), so it draws with the item's fill alpha × its node alpha,
        // not the tape's fill.
        let cardinal = tape.cardinal_fill_alpha.expect("list item fill");
        assert!((cardinal - 0.5 * 0.8).abs() < 1e-6, "cardinal fill {cardinal}");
    }
}
