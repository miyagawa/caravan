# bead: `bead run` installs the project first when .bead/ doesn't match it (no install yet,
# the cpanfile or cpanfile.snapshot changed, a build is gone), with the snapshot's versions
# and the last feature selection, after one line on stderr; --frozen fails rather than
# write the snapshot. `bead exec` never installs. Concurrent runs install once.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use JSON::PP;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();
my $notice = qr/^bead run: .*; installing the project first/m;

subtest 'a fresh project' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");

    $app->cmd($bead, "exec", "perl", "-MTry::Tiny", "-e1");
    isnt $app->exit_code, 0, "exec doesn't install";
    like $app->stderr, qr/run `bead install` first/;
    ok !$app->dir->child('.bead/env.json')->exists;

    $app->cmd($bead, "run", "--frozen", "-MTry::Tiny", "-e", 'print "ok\n"');
    isnt $app->exit_code, 0, "run --frozen with no snapshot fails";
    like $app->stderr, qr/--frozen .*there's none here/;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "and doesn't write one";

    $app->cmd($bead, "run", "-MTry::Tiny", "-e", 'print "ok\n"');
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "ok\n", "the install's output isn't on stdout";
    like $app->stderr, qr/^bead run: the project isn't installed yet; installing the project first, writing cpanfile.snapshot \(features: none\)$/m;
    ok $app->dir->child('cpanfile.snapshot')->exists, "the first run writes the snapshot";
    my $env = decode_json($app->dir->child('.bead/env.json')->slurp);
    like $env->{inputs}{cpanfile}, qr/^[0-9a-f]{64}$/, "env.json records the cpanfile's hash";
    like $env->{inputs}{snapshot}, qr/^[0-9a-f]{64}$/, "and the snapshot's";
    is_deeply $env->{features}, [], "and the feature selection";

    $app->cmd($bead, "run", "-MTry::Tiny", "-e", 'print "again\n"');
    is $app->stdout, "again\n";
    unlike $app->stderr, $notice, "up to date: no install";

    $app->cmd($bead, "exec", "perl", "-MTry::Tiny", "-e", 'print "exec\n"');
    is $app->stdout, "exec\n";
    is $app->stderr, "", "exec says nothing when it's up to date";
};

# an env.json from an older bead, whose @INC isolation left the vendor dirs on: exec says
# so, and run installs again, writing the current one
subtest 'an env.json from an older bead' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    my $file = $app->dir->child('.bead/env.json');
    my $env = decode_json($file->slurp);
    my $current = $env->{version};
    $env->{version} = 1;
    $file->spew(encode_json($env));

    $app->cmd($bead, "exec", "perl", "-e", 'print "exec\n"');
    is $app->stdout, "exec\n";
    like $app->stderr, qr/^! \.bead\/env\.json is from an older bead, .*; run `bead install` \(or `bead run`, which installs first\) to update it\.$/m, "exec warns" or diag $app->stderr;

    $app->cmd($bead, "run", "-MTry::Tiny", "-e", 'print "ok\n"');
    is $app->stdout, "ok\n" or diag $app->stderr;
    like $app->stderr, qr/^bead run: its env\.json is from an older bead; installing the project first/m;
    is decode_json($file->slurp)->{version}, $current, "env.json rewritten";
    $app->cmd($bead, "exec", "perl", "-e1");
    is $app->stderr, "", "then exec is quiet";
};

subtest 'the cpanfile changes' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    my $snap = $app->dir->child('cpanfile.snapshot')->slurp;

    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
    $app->cmd($bead, "exec", "perl", "-e", 'print "exec\n"');
    is $app->exit_code, 0;
    like $app->stderr, qr/cpanfile has changed since the last `bead install`/, "exec warns";
    unlike $app->stderr, $notice, "and doesn't install";

    $app->cmd($bead, "run", "--frozen", "-MClass::Tiny", "-e", 'print "frozen\n"');
    isnt $app->exit_code, 0, "run --frozen: the snapshot would change";
    like $app->stderr, qr/Class::Tiny.*isn't in cpanfile\.snapshot/;
    is $app->dir->child('cpanfile.snapshot')->slurp, $snap, "the snapshot is as it was";

    $app->cmd($bead, "run", "-MClass::Tiny", "-e", 'print "ct\n"');
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "ct\n";
    like $app->stderr, qr/^bead run: the cpanfile changed since the last install; installing the project first, with cpanfile.snapshot's versions \(features: none\)$/m;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Class-Tiny-/m, "the snapshot has it";

    # a pull that changes only the snapshot
    my $s = $app->dir->child('cpanfile.snapshot');
    $s->spew($s->slurp . "\n");
    $app->cmd($bead, "run", "-e", 'print "snap\n"');
    like $app->stderr, qr/^bead run: cpanfile.snapshot changed since the last install;/m;

    # a frozen run installs what the snapshot pins
    $app->write_cpanfile("requires 'Class::Tiny';\n");
    $app->cmd($bead, "run", "--frozen", "-MClass::Tiny", "-e", 'print "frozen\n"');
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "frozen\n";
    like $app->stderr, $notice;
};

subtest 'the last feature selection' => sub {
    my $app = cli();
    $app->write_cpanfile(<<'CF');
requires 'Try::Tiny';
feature 'tf', 'Test::Fatal' => sub {
    requires 'Test::Fatal';
};
CF
    $app->cmd_ok($bead, "install", "--feature", "tf");
    $app->write_file("cpanfile", $app->dir->child('cpanfile')->slurp . "requires 'Class::Tiny';\n");
    $app->cmd($bead, "run", "-e", 'print eval { require Test::Fatal; require Class::Tiny; 1 } ? "yes\n" : "no\n"');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^bead run: .*\(features: tf\)$/m, "the notice names the features";
    is $app->stdout, "yes\n", "and the install keeps them";
};

subtest 'a build is gone' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    my $env = decode_json($app->dir->child('.bead/env.json')->slurp);
    my ($lib) = @{$env->{inc}};
    my $build = Path::Tiny::path($lib)->parent->parent;
    ok $build->child('blib')->exists, "the build";
    $build->remove_tree({ safe => 0 });

    $app->cmd($bead, "exec", "perl", "-e1");
    like $app->stderr, qr/a build this project uses is gone/, "exec warns";

    $app->cmd($bead, "run", "-MTry::Tiny", "-e", 'print "back\n"');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^bead run: a build it uses is gone \(\Q$lib\E\); installing the project first/m;
    is $app->stdout, "back\n";
};

subtest 'concurrent runs install once' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\nrequires 'Class::Tiny';\n");
    $app->write_file("go.sh", <<"SH");
for i in 1 2 3; do
  ( '$bead' run -MTry::Tiny -MClass::Tiny -e 'print "ran\\n"' > out.\$i 2> err.\$i; echo \$? > code.\$i ) &
done
wait
SH
    $app->cmd_ok("sh", "go.sh");
    my $notices = 0;
    for my $i (1..3) {
        is $app->dir->child("code.$i")->slurp, "0\n", "run $i succeeded" or diag $app->dir->child("err.$i")->slurp;
        is $app->dir->child("out.$i")->slurp, "ran\n";
        $notices++ if $app->dir->child("err.$i")->slurp =~ $notice;
    }
    is $notices, 1, "one of them installed; the others waited and found it installed";
};

done_testing;
