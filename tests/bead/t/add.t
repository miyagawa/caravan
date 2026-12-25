# bead: `carmel add` / `carmel remove` (also `bead add` / `bead remove`) edit the
# cpanfile's requires lines and install; a failed install restores the cpanfile.
use strict;
use Test::More;
use Bead::Test::CLI 'carmel';

subtest 'carmel add / remove' => sub {
    my $app = cli();

    $app->run_fails("add", "Hash::MultiValue~>= 0.10");
    like $app->stderr, qr/write the range right after the name: 'Hash::MultiValue>=0\.10'/;

    $app->run_ok("add", "Try::Tiny", "Hash::MultiValue>=0.10", "File::pushd>=1.0,<2");
    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    like $cpanfile, qr/^requires 'Try::Tiny';$/m;
    like $cpanfile, qr/^requires 'Hash::MultiValue', '0.10';$/m;
    like $cpanfile, qr/^requires 'File::pushd', '>= 1.0, < 2';$/m;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    $app->run_ok("exec", "perl", "-MHash::MultiValue", "-e", "print 'ok'");
    is $app->stdout, "ok";

    $app->run_ok("add", "--test", "Test::Fatal");
    like $app->dir->child('cpanfile')->slurp, qr/on 'test' => sub \{\n    requires 'Test::Fatal';\n\};/;

    $app->run_ok("remove", "Hash::MultiValue");
    unlike $app->dir->child('cpanfile')->slurp, qr/Hash::MultiValue/;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    my $before = $app->dir->child('cpanfile')->slurp;
    $app->run_fails("add", "No::Such::Module::Bead");
    is $app->dir->child('cpanfile')->slurp, $before, "cpanfile restored after a failed add";

    $app->run_fails("remove", "Not::There");
    like $app->stderr, qr/Not::There isn't in/;
};

subtest 'a cpanfile that isn\'t UTF-8 (PER-116)' => sub {
    my $app = cli();
    # Perl source needn't be UTF-8: a Latin-1 comment must survive an edit, byte for byte
    $app->dir->child('cpanfile')->spew_raw("# caf\xe9 dependencies\nrequires 'Try::Tiny';\n");
    $app->run_ok("add", "Hash::MultiValue");
    is $app->dir->child('cpanfile')->slurp_raw, "# caf\xe9 dependencies\nrequires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Try-Tiny-/;

    my $before = $app->dir->child('cpanfile')->slurp_raw;
    $app->run_fails("add", "No::Such::Module::Bead");
    is $app->dir->child('cpanfile')->slurp_raw, $before, "restored byte for byte";
};

done_testing;
