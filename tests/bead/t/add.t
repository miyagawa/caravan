# bead: `bead add` / `bead remove` edit the cpanfile's requires lines and install; a
# failed install restores the cpanfile. The carmel front end has neither, as Carmel.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

# a dist that resolves and fails to build: an add that gets past the name checks, to the
# install, and fails there
sub failing_dist {
    my $dir = shift->child('failbuild');
    $dir->child('lib/Bead')->mkpath;
    $dir->child('lib/Bead/FailBuild.pm')->spew("package Bead::FailBuild; our \$VERSION = '1.0'; 1;\n");
    $dir->child('Makefile.PL')->spew("die qq{this dist doesn't build\\n};\n");
    return "Bead::FailBuild=./failbuild";
}

subtest 'bead add / remove' => sub {
    my $app = cli();
    my $run_ok = sub { $app->cmd_ok($bead, @_) };
    my $run_fails = sub { $app->cmd($bead, @_); isnt $app->exit_code, 0, "bead @_ fails" };

    $run_fails->("add", "Hash::MultiValue~>= 0.10");
    like $app->stderr, qr/write the range right after the name: 'Hash::MultiValue>=0\.10'/;

    $run_ok->("add", "Try::Tiny", "Hash::MultiValue>=0.10", "File::pushd>=1.0,<2");
    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    like $cpanfile, qr/^requires 'Try::Tiny';$/m;
    like $cpanfile, qr/^requires 'Hash::MultiValue', '0.10';$/m;
    like $cpanfile, qr/^requires 'File::pushd', '>= 1.0, < 2';$/m;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    $app->cmd_ok($bead, "exec", "perl", "-MHash::MultiValue", "-e", "print 'ok'");
    is $app->stdout, "ok";

    $run_ok->("add", "--test", "Test::Fatal");
    like $app->dir->child('cpanfile')->slurp, qr/on 'test' => sub \{\n    requires 'Test::Fatal';\n\};/;

    $run_ok->("remove", "Hash::MultiValue");
    unlike $app->dir->child('cpanfile')->slurp, qr/Hash::MultiValue/;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    my $before = $app->dir->child('cpanfile')->slurp;
    $run_fails->("add", failing_dist($app->dir));
    like $app->stderr, qr/^! Restored \S*cpanfile$/m, "the install failed, and the cpanfile was put back" or diag $app->stderr;
    is $app->dir->child('cpanfile')->slurp, $before, "cpanfile restored after a failed add";

    $run_fails->("remove", "Not::There");
    like $app->stderr, qr/Not::There isn't in/;
};

subtest 'a cpanfile that isn\'t UTF-8 (PER-116)' => sub {
    my $app = cli();
    my $run_ok = sub { $app->cmd_ok($bead, @_) };
    my $run_fails = sub { $app->cmd($bead, @_); isnt $app->exit_code, 0, "bead @_ fails" };
    # Perl source needn't be UTF-8: a Latin-1 comment must survive an edit, byte for byte
    $app->dir->child('cpanfile')->spew_raw("# caf\xe9 dependencies\nrequires 'Try::Tiny';\n");
    $run_ok->("add", "Hash::MultiValue");
    is $app->dir->child('cpanfile')->slurp_raw, "# caf\xe9 dependencies\nrequires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Try-Tiny-/;

    my $before = $app->dir->child('cpanfile')->slurp_raw;
    $run_fails->("add", failing_dist($app->dir));
    like $app->stderr, qr/^! Restored /m or diag $app->stderr;
    is $app->dir->child('cpanfile')->slurp_raw, $before, "restored byte for byte";
};

subtest 'carmel add / remove are unknown commands, as in Carmel' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    for my $cmd (qw(add remove rm)) {
        $app->cmd($bead, "carmel", $cmd, "Hash::MultiValue");
        is $app->exit_code, 255, "carmel $cmd dies, as Carmel's unknown command does";
        is $app->stderr, "Can't find command '$cmd': run `carmel help` to see the list of commands.\n";
    }
    is $app->dir->child('cpanfile')->slurp, "requires 'Try::Tiny';\n", "the cpanfile is unchanged";
    # a recipe file that doesn't parse is bead's to report for its own commands, not these
    $app->dir->child('vendor/prefs')->mkpath;
    $app->dir->child('vendor/prefs/broken.yml')->spew("---\nmatch: [unclosed\n");
    for my $cmd (qw(add remove test-deps)) {
        $app->cmd($bead, "carmel", $cmd, "Hash::MultiValue");
        is $app->exit_code, 255, "carmel $cmd with a broken recipe file";
        is $app->stderr, "Can't find command '$cmd': run `carmel help` to see the list of commands.\n";
    }
};

done_testing;
