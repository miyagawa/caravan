# bead: `bead add` and `bead remove` edit one statement of the cpanfile, never one inside a
# feature or other block it wasn't meant for (PER-151); the arguments are checked before
# anything is written; and an interrupted add puts the cpanfile back.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use POSIX ();
use Time::HiRes ();

my $bead = Bead::Test::bead_bin();

sub dist {
    my ($app, $module, $makefile_pl_code) = @_;
    (my $name = $module) =~ s/::/-/g;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    my $root = $app->dir->child("vendor/$name-1");
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\n} . ($makefile_pl_code // '') . qq{WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"1","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"1"}}}\n));
    "./vendor/$name-1";
}

subtest 'a top-level add after a feature block is top-level' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdOpt Bead::Test::EdTop);
    $app->write_cpanfile("feature 'opt' => sub {\n    requires 'Bead::Test::EdOpt', url => 'file:vendor/Bead-Test-EdOpt-1';\n};\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "add", "./vendor/Bead-Test-EdTop-1");
    is $app->dir->child('cpanfile')->slurp,
      "requires 'Bead::Test::EdTop', url => 'file:vendor/Bead-Test-EdTop-1';\nfeature 'opt' => sub {\n    requires 'Bead::Test::EdOpt', url => 'file:vendor/Bead-Test-EdOpt-1';\n};\n",
      "not inside the feature";
    $app->cmd_ok($bead, "exec", "perl", "-MBead::Test::EdTop", "-e", 'print $Bead::Test::EdTop::VERSION');
    is $app->stdout, "1", "and loadable";
};

subtest 'an add that replaces a requirement says it changes it' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "add", "Try::Tiny>=0.1,<2");
    like $app->stderr, qr/^Changing Try::Tiny's requirement: any -> >= 0\.1, < 2$/m, "the old requirement and the new one" or diag $app->stderr;
    unlike $app->stderr, qr/Adding/;
    $app->write_cpanfile("requires 'Try::Tiny', '0.1';\n");
    $app->cmd_ok($bead, "add", "Try::Tiny");
    like $app->stderr, qr/^Changing Try::Tiny's requirement: >= 0\.1 -> any$/m, "a bare version is a minimum" or diag $app->stderr;
    # another section's requirement isn't this one's
    $app->cmd_ok($bead, "add", "--test", "Try::Tiny");
    like $app->stderr, qr/^Adding Try::Tiny to cpanfile$/m, "a new one in the test section is added" or diag $app->stderr;
};

subtest 'a line bead can\'t edit alone is refused, naming it' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdA Bead::Test::EdB);
    my $cf = "requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1'; requires 'Bead::Test::EdB', url => 'file:vendor/Bead-Test-EdB-1';\n";
    $app->write_cpanfile($cf);
    $app->cmd_ok($bead, "install");
    $app->cmd($bead, "remove", "Bead::Test::EdB");
    isnt $app->exit_code, 0, "two statements on a line";
    like $app->stderr, qr/cpanfile:1: bead can't edit Bead::Test::EdB there.*change it by hand/;
    is $app->dir->child('cpanfile')->slurp, $cf, "the cpanfile is as it was";
};

# PER-189: recommends and suggests go too, in every phase
subtest 'remove drops recommends and suggests' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdA Bead::Test::EdB);
    $app->write_cpanfile(<<'CF');
requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1';
requires 'Bead::Test::EdB', url => 'file:vendor/Bead-Test-EdB-1';
recommends 'Bead::Test::EdB';
on test => sub {
    suggests 'Bead::Test::EdB';
};
CF
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "remove", "Bead::Test::EdB");
    is $app->dir->child('cpanfile')->slurp, "requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1';\non test => sub {\n};\n";
};

subtest 'arguments are checked before a project is started' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->cmd_ok($bead, "add", "--test", "--help");
    like $app->stdout, qr/bead add/, "the help";
    ok !$app->dir->child($_)->exists, "no $_" for qw(cpanfile .gitignore);

    for my $bad ('Plack@', 'Plack>=abc', 'Moose>=2,<1', '--bogus', '--phase=nope Foo') {
        $app->cmd($bead, "add", split / /, $bad);
        isnt $app->exit_code, 0, "$bad fails";
        unlike $app->stdout, qr/Created|Adding/, "$bad: nothing created or added";
        unlike $app->stderr, qr/Restored|Removed/;
        ok !$app->dir->child('cpanfile')->exists, "$bad: no cpanfile";
    }
    like $app->stderr, qr/^error: invalid value 'nope' for '--phase <NAME>': it's runtime, test/;
    $app->cmd($bead, "add", "--bogus", "Foo");
    like $app->stderr, qr/unexpected argument '--bogus' found/;

    # in a project too: a bad range is refused before the cpanfile changes
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "add", "Moose>=2,<1");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/minimum 2 exceeds maximum 1/;
    unlike $app->stdout . $app->stderr, qr/Adding|Restored/;
};

subtest 'Ctrl-C during the install restores the cpanfile' => sub {
    my $app = cli();
    my $started = $app->dir->child('started');
    dist($app, 'Bead::Test::EdSlow', "open my \$fh, '>', '$started'; close \$fh; sleep 60;\n");
    $app->write_cpanfile("# deps\n");
    my %env = $app->_env;
    my $pid = fork // die;
    if (!$pid) {
        @ENV{keys %env} = values %env;
        chdir $app->dir or die;
        open STDOUT, '>', $app->dir->child('out') or die;
        open STDERR, '>', $app->dir->child('err') or die;
        exec $bead, "add", "./vendor/Bead-Test-EdSlow-1";
        POSIX::_exit(127);
    }
    my $deadline = time + 60;
    Time::HiRes::sleep(0.1) until -e $started || time > $deadline;
    ok -e $started, "the build started" or diag $app->dir->child('err')->slurp;
    like $app->dir->child('cpanfile')->slurp, qr/EdSlow/, "the cpanfile has it meanwhile";
    kill 'INT', $pid;
    waitpid $pid, 0;
    is $? & 127, POSIX::SIGINT(), "bead died of the SIGINT";
    is $app->dir->child('cpanfile')->slurp, "# deps\n", "the cpanfile is as it was";
    like $app->dir->child('err')->slurp, qr/! Restored .*cpanfile/;
};

# bead edits only a line perl says declares the module, and only one plain statement there;
# the edit is evaluated before it's written, and one that wouldn't change the requirements as
# asked is refused, with the cpanfile left as it is
subtest 'statement modifiers, loops and barewords are refused' => sub {
    my $app = cli();
    for my $cf ("requires 'Importer', '0.014' if \$^O ne 'MSWin32';\n", "requires \$_ for qw(Importer);\n", "requires Importer => '0.020';\n") {
        $app->write_cpanfile($cf);
        $app->cmd($bead, "add", 'Importer@0.025');
        isnt $app->exit_code, 0, "add: $cf";
        like $app->stderr, qr/cpanfile:1: bead can't edit Importer there.*change it by hand/;
        unlike $app->stdout . $app->stderr, qr/Adding/;
        is $app->dir->child('cpanfile')->slurp, $cf, "the cpanfile is as it was";
        $app->cmd($bead, "remove", 'Importer');
        isnt $app->exit_code, 0, "remove: $cf";
        like $app->stderr, qr/cpanfile:1: bead can't edit Importer there/;
        is $app->dir->child('cpanfile')->slurp, $cf;
    }
};

subtest 'a SOURCE path from a subdirectory' => sub {
    my $app = cli();
    dist($app, 'Bead::Test::EdSub');
    $app->write_cpanfile("# deps\n");
    $app->dir->child('sub')->mkpath;
    $app->cmd_in_dir('sub', $bead, "add", "../vendor/Bead-Test-EdSub-1");
    is $app->exit_code, 0, "found from where bead was run" or diag $app->stderr;
    is $app->dir->child('cpanfile')->slurp, "# deps\nrequires 'Bead::Test::EdSub', url => 'file:vendor/Bead-Test-EdSub-1';\n", "written relative to the cpanfile";
};

subtest 'add arguments' => sub {
    my $app = cli();
    $app->write_cpanfile("# deps\n");
    $app->cmd($bead, "add", 'Try::Tiny@0.30@2');
    isnt $app->exit_code, 0, "a version version.pm can't read";
    like $app->stderr, qr/invalid version '0\.30\@2'/;
    unlike $app->stdout . $app->stderr, qr/Adding|Restored/, "refused before the cpanfile is written";
    $app->cmd($bead, "add", 'Try::Tiny==0.30', 'Try::Tiny>=0.31');
    isnt $app->exit_code, 0, "one module twice";
    like $app->stderr, qr/Try::Tiny is given more than once/;
    unlike $app->stdout . $app->stderr, qr/Adding/;
    is $app->dir->child('cpanfile')->slurp, "# deps\n";

    # a module name is a module, even with a directory of that name
    $app->dir->child('Importer')->mkpath;
    $app->cmd_ok($bead, "add", "--build", "Importer");
    unlike $app->stderr, qr/Can't tell which module/, "Importer is the module, not ./Importer";
    like $app->dir->child('cpanfile')->slurp, qr/requires 'Importer'/;
    like $app->stderr . $app->stdout, qr/doesn't install it: build requirements are for a dist's own build/, "--build says it installs nothing";
};

done_testing;
