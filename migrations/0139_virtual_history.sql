-- Existing grants confer no replay access.
ALTER TABLE virtual_profile_grants DROP CONSTRAINT virtual_profile_grants_operation_check,
    ADD CHECK (operation IN ('read','execute','review','publish','history'));
