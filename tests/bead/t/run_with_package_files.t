# bead: `bead run --with` in a project, with a package that both a project dist and an extra's
# dist declare. JSON::PP::Boolean is in JSON-PP (JSON/PP/Boolean.pm) and in Types-Serialiser
# (in Types/Serialiser.pm): two files, so neither hides the other, and the extra installs
# whichever side the project is on. A dist that ships the project's own file is still
# refused, saying which file. The hint to `bead add` follows a conflict with the project's
# versions only, and a perl --with asks for is the extra's requirement, not BEAD_PERL's.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;

delete $ENV{BEAD_PERL};
local $ENV{BEAD_NO_AUDIT} = 1;

my $web = Bead::Test::Web->new;
# Bead::Test::Bool::Boolean in a file of its own, as JSON-PP has it
$web->release('Bead-Test-Bool', '2', packages => { 'Bead::Test::Bool::Boolean' => '2' });
# and declared in Ser.pm, at the dist's version (1), as Types-Serialiser has it
$web->release('Bead-Test-Ser', '1', files => {
    'lib/Bead/Test/Ser.pm' => qq{package Bead::Test::Ser;\nour \$VERSION = "1";\npackage Bead::Test::Bool::Boolean;\n1;\n},
});
# a dist that ships Bead/Test/Bool/Boolean.pm itself
$web->release('Bead-Test-Hide', '1', files => {
    'lib/Bead/Test/Bool/Boolean.pm' => qq{package Bead::Test::Bool::Boolean;\nour \$VERSION = "9";\n1;\n},
});
# needs Bead-Test-Bool only to build: it's in the snapshot, not on @INC
$web->release('Bead-Test-Tool', '1', files => {
    'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Tool", VERSION => "1", BUILD_REQUIRES => { "Bead::Test::Bool" => 0 });\n},
});
# a second Ser, built for the first time where the project asks for Bead::Test::Bool::Boolean
$web->release('Bead-Test-Ser2', '1', files => {
    'lib/Bead/Test/Ser2.pm' => qq{package Bead::Test::Ser2;\nour \$VERSION = "1";\npackage Bead::Test::Bool::Boolean;\n1;\n},
});
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $both = 'require Bead::Test::Bool; require Bead::Test::Ser; print "ok\n"';

# the project has the file, the extra declares the package elsewhere
my $bool = cli(clean => 1);
$bool->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Bool';\n");
$bool->run_ok("install");
my $snapshot = $bool->dir->child("cpanfile.snapshot")->slurp;
$bool->run("run", "--with", "Bead::Test::Ser", "-e", $both);
is $bool->exit_code, 0, "an extra that declares a package of the project's in a file of its own installs" or diag $bool->stderr;
is $bool->stdout, "ok\n", "and runs with both";
unlike $bool->stderr, qr/didn't install|hide/, "nothing refused";
is $bool->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the same file in both: refused, naming the file and both dists
$bool->run("run", "--with", "Bead::Test::Hide", "-e", 'print "ran\n"');
isnt $bool->exit_code, 0, "an extra that ships a file of the project's is refused";
is $bool->stdout, "", "and runs nothing";
like $bool->stderr, qr{^error: Bead/Test/Bool/Boolean\.pm is in both Bead-Test-Bool-2 \(the project's\) and Bead-Test-Hide-1 \(what --with adds\)}m, "naming the file and both dists" or diag $bool->stderr;
unlike $bool->stderr, qr/didn't install/, "not as a failed install";
unlike $bool->stderr, qr/bead add/, "no hint to bead add: the project's versions aren't the conflict";

# the hint: after a conflict with the project's versions, and nothing else
$bool->run("run", "--with", "Bead::Test::Bool>=3", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/== 2 +the project's cpanfile\.snapshot \(Bead-Test-Bool-2\)/, "a conflict with the project's version" or diag $bool->stderr;
like $bool->stderr, qr/to let them change, add the module to the project with `bead add`/, "says how to let it change";
$bool->run("run", "--with", "Bead::Test::Nowhere", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/Bead::Test::Nowhere isn't on/, "a module no index has" or diag $bool->stderr;
unlike $bool->stderr, qr/bead add/, "has no hint to bead add";

# a perl --with asks for: the extra's requirement, not the cpanfile's or BEAD_PERL's
$bool->run("run", "--with", "perl>=5.999", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/^error: --with perl>=5\.999 needs perl >= 5\.999, and the project's perl is \S+/m, "the extra's requirement on perl" or diag $bool->stderr;
unlike $bool->stderr, qr/BEAD_PERL|cpanfile requires/, "not BEAD_PERL's or the cpanfile's";
unlike $bool->stderr, qr/bead add/, "and no hint to bead add";
my $outside = cli(clean => 1);
$outside->run("run", "--with", "perl>=5.999", "-e", 1);
isnt $outside->exit_code, 0;
like $outside->stderr, qr/^error: --with perl>=5\.999 needs perl >= 5\.999, and the script runs with perl \S+/m, "outside a project too" or diag $outside->stderr;
unlike $outside->stderr, qr/BEAD_PERL|cpanfile requires/;

# the other way: the project declares the package, the extra has its file
my $ser = cli(clean => 1);
$ser->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ser';\n");
$ser->run_ok("install");
$snapshot = $ser->dir->child("cpanfile.snapshot")->slurp;
like $snapshot, qr/Bead-Test-Ser-1\n.*?provides:\n(?: +\S+ \S+\n)*? +Bead::Test::Bool::Boolean 1\n/s, "the project's snapshot has the package in Bead-Test-Ser-1";
$ser->run("run", "--with", "Bead::Test::Bool", "-e", $both);
is $ser->exit_code, 0, "an extra with the file of a package the project declares installs" or diag $ser->stderr;
is $ser->stdout, "ok\n", "and runs with both";
is $ser->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the project asks for the shared package itself: its dist provides it, not the extra that
# declares it at another version
my $direct = cli(clean => 1);
$direct->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Bool::Boolean';\n");
$direct->run_ok("install");
$snapshot = $direct->dir->child("cpanfile.snapshot")->slurp;
$direct->run("run", "--with", "Bead::Test::Ser2", "-e", 'require Bead::Test::Ser2; require Bead::Test::Bool::Boolean; print "ok\n"');
is $direct->exit_code, 0, "an extra that declares the package the project asks for installs" or diag $direct->stderr;
is $direct->stdout, "ok\n", "and runs with both";
is $direct->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the project has Bead-Test-Bool only to build a dist: it's not on @INC, so it hides nothing
my $tool = cli(clean => 1);
$tool->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Tool';\n");
$tool->run_ok("install");
like $tool->dir->child("cpanfile.snapshot")->slurp, qr/Bead-Test-Bool-2/, "the snapshot has the build-only dist";
$tool->run("run", "--with", "Bead::Test::Hide", "-e", 'require Bead::Test::Hide; print "ok\n"');
is $tool->exit_code, 0, "an extra with a file of a dist the project only builds with installs" or diag $tool->stderr;
is $tool->stdout, "ok\n";
$tool->run("run", "--with", "Bead::Test::Ser", "-e", 'require Bead::Test::Ser; print "ok\n"');
is $tool->exit_code, 0, "and one that declares its package" or diag $tool->stderr;

done_testing;
