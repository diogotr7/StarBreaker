//! Bound name lookup and property expansion while building DataCore indexes.

use crate::enums::DataType;
use crate::types::{PropertyDefinition, StructDefinition};
use crate::ParseError;
use starbreaker_common::ParseError as CommonParseError;

// LIVE uses at most six parent levels and 33,302 flattened properties.
const MAX_PARENT_DEPTH: usize = 64;
const MAX_FLATTENED_PROPERTIES: usize = 262_144;
const MAX_STRUCT_NAME_BYTES: usize = 16 * 1024 * 1024;

pub(crate) struct StructNames<'a> {
    table: &'a [u8],
    remaining: usize,
}

impl<'a> StructNames<'a> {
    pub(crate) fn new(table: &'a [u8]) -> Self {
        Self {
            table,
            remaining: MAX_STRUCT_NAME_BYTES,
        }
    }

    pub(crate) fn read(&mut self, offset: i32) -> Result<&'a str, ParseError> {
        let Some(tail) = self.table.get(offset as usize..) else {
            return Ok("");
        };
        let scan = &tail[..tail.len().min(self.remaining)];
        let end = match scan.iter().position(|&byte| byte == 0) {
            Some(end) => {
                self.remaining -= end + 1;
                end
            }
            None if scan.len() == tail.len() => {
                self.remaining -= scan.len();
                scan.len()
            }
            None => return Err(ParseError::ResourceLimit("struct name bytes")),
        };
        Ok(std::str::from_utf8(&scan[..end]).unwrap_or("<invalid utf8>"))
    }
}

fn invalid(message: &str) -> ParseError {
    CommonParseError::InvalidLayout(message.into()).into()
}

pub(crate) fn flatten_properties(
    definitions: &[StructDefinition],
    property_count: usize,
) -> Result<Vec<Box<[u16]>>, ParseError> {
    for definition in definitions {
        let count = definition.attribute_count as usize;
        let first = definition.first_attribute_index as usize;
        if count != 0 && first + count > property_count.min(u16::MAX as usize + 1) {
            return Err(invalid("invalid DataCore property range"));
        }
    }

    let mut remaining = MAX_FLATTENED_PROPERTIES;
    let mut cache = Vec::with_capacity(definitions.len());
    let mut chain = Vec::with_capacity(MAX_PARENT_DEPTH);
    for definition in definitions {
        chain.clear();
        let mut current = definition;
        loop {
            if chain.len() == MAX_PARENT_DEPTH {
                return Err(ParseError::ResourceLimit("struct inheritance depth"));
            }
            chain.push(current);
            let parent = current.parent_type_index;
            if parent == -1 {
                break;
            }
            current = definitions
                .get(parent as usize)
                .ok_or_else(|| invalid("invalid DataCore parent struct index"))?;
        }

        let count = chain.iter().map(|def| def.attribute_count as usize).sum();
        remaining = remaining
            .checked_sub(count)
            .ok_or(ParseError::ResourceLimit("flattened properties"))?;
        let mut indices = Vec::with_capacity(count);
        for ancestor in chain.iter().rev() {
            let first = ancestor.first_attribute_index as usize;
            let end = first + ancestor.attribute_count as usize;
            indices.extend((first..end).map(|index| index as u16));
        }
        cache.push(indices.into_boxed_slice());
    }
    Ok(cache)
}

pub(crate) fn weak_pointer_reachability(
    properties: &[Box<[u16]>],
    definitions: &[PropertyDefinition],
) -> Result<Vec<bool>, ParseError> {
    let mut dependents = vec![Vec::new(); properties.len()];
    let mut result = vec![false; properties.len()];
    for (source, indices) in properties.iter().enumerate() {
        for &index in indices.iter() {
            let property = &definitions[index as usize];
            match DataType::try_from(property.data_type) {
                Ok(DataType::WeakPointer | DataType::Reference) => result[source] = true,
                Ok(DataType::Class | DataType::StrongPointer) => {
                    let target = property.struct_index as usize;
                    dependents
                        .get_mut(target)
                        .ok_or_else(|| invalid("invalid DataCore property struct index"))?
                        .push(source);
                }
                _ => {}
            }
        }
    }

    let mut pending: Vec<_> = result
        .iter()
        .enumerate()
        .filter_map(|(index, &weak)| weak.then_some(index))
        .collect();
    while let Some(target) = pending.pop() {
        for &source in &dependents[target] {
            if !result[source] {
                result[source] = true;
                pending.push(source);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StringId2;

    fn definition(parent: i32, first: u16, count: u16) -> StructDefinition {
        StructDefinition {
            name_offset: StringId2(0),
            parent_type_index: parent,
            attribute_count: count,
            first_attribute_index: first,
            struct_size: 0,
        }
    }

    #[test]
    fn flattened_properties_keep_parent_first() {
        let definitions = [definition(-1, 0, 2), definition(0, 2, 1)];
        let properties = flatten_properties(&definitions, 3).unwrap();
        assert_eq!(properties[1].as_ref(), &[0, 1, 2]);
        assert!(flatten_properties(&definitions, 2).is_err());
    }

    #[test]
    fn inheritance_depth_accepts_the_limit_and_rejects_more() {
        let definitions: Vec<_> = (0..=MAX_PARENT_DEPTH)
            .map(|index| definition(index as i32 - 1, 0, 0))
            .collect();
        assert!(flatten_properties(&definitions[..MAX_PARENT_DEPTH], 0).is_ok());
        assert!(matches!(
            flatten_properties(&definitions, 0),
            Err(ParseError::ResourceLimit("struct inheritance depth"))
        ));
    }

    #[test]
    fn flattened_property_budget_counts_shared_definitions() {
        let definitions = vec![definition(-1, 0, 4096); MAX_FLATTENED_PROPERTIES / 4096 + 1];
        assert!(matches!(
            flatten_properties(&definitions, 4096),
            Err(ParseError::ResourceLimit("flattened properties"))
        ));
    }
}
