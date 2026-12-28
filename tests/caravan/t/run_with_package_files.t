# caravan: `caravan run --with` in a project, with a package that both a project dist and an extra's
# dist declare. JSON::PP::Boolean is in JSON-PP (JSON/PP/Boolean.pm) and in Types-Serialiser
# (in Types/Serialiser.pm): two files, so neither hides the other, and the extra installs
# whichever side the project is on. A dist that ships the project's own file is still
# refused, saying which file. The hint to `caravan add` follows a conflict with the project's
# versions only, and a perl --with asks for is the extra's requirement, not CARAVAN_PERL's.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

delete $ENV{CARAVAN_PERL};
local $ENV{CARAVAN_NO_AUDIT} = 1;

my $web = Caravan::Test::Web->new;
# Caravan::Test::Bool::Boolean in a file of its own, as JSON-PP has it
$web->release('Caravan-Test-Bool', '2', packages => { 'Caravan::Test::Bool::Boolean' => '2' });
# and declared in Ser.pm, at the dist's version (1), as Types-Serialiser has it
$web->release('Caravan-Test-Ser', '1', files => {
    'lib/Caravan/Test/Ser.pm' => qq{package Caravan::Test::Ser;\nour \$VERSION = "1";\npackage Caravan::Test::Bool::Boolean;\n1;\n},
});
# a dist that ships Caravan/Test/Bool/Boolean.pm itself
$web->release('Caravan-Test-Hide', '1', files => {
    'lib/Caravan/Test/Bool/Boolean.pm' => qq{package Caravan::Test::Bool::Boolean;\nour \$VERSION = "9";\n1;\n},
});
# needs Caravan-Test-Bool only to build: it's in the snapshot, not on @INC
$web->release('Caravan-Test-Tool', '1', files => {
    'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Tool", VERSION => "1", BUILD_REQUIRES => { "Caravan::Test::Bool" => 0 });\n},
});
# a second Ser, built for the first time where the project asks for Caravan::Test::Bool::Boolean
$web->release('Caravan-Test-Ser2', '1', files => {
    'lib/Caravan/Test/Ser2.pm' => qq{package Caravan::Test::Ser2;\nour \$VERSION = "1";\npackage Caravan::Test::Bool::Boolean;\n1;\n},
});
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;

my $both = 'require Caravan::Test::Bool; require Caravan::Test::Ser; print "ok\n"';

# the project has the file, the extra declares the package elsewhere
my $bool = cli(clean => 1);
$bool->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Bool';\n");
$bool->run_ok("install");
my $snapshot = $bool->dir->child("cpanfile.snapshot")->slurp;
$bool->run("run", "--with", "Caravan::Test::Ser", "-e", $both);
is $bool->exit_code, 0, "an extra that declares a package of the project's in a file of its own installs" or diag $bool->stderr;
is $bool->stdout, "ok\n", "and runs with both";
unlike $bool->stderr, qr/didn't install|hide/, "nothing refused";
is $bool->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the same file in both: refused, naming the file and both dists
$bool->run("run", "--with", "Caravan::Test::Hide", "-e", 'print "ran\n"');
isnt $bool->exit_code, 0, "an extra that ships a file of the project's is refused";
is $bool->stdout, "", "and runs nothing";
like $bool->stderr, qr{^error: Caravan/Test/Bool/Boolean\.pm is in both Caravan-Test-Bool-2 \(the project's\) and Caravan-Test-Hide-1 \(what --with adds\)}m, "naming the file and both dists" or diag $bool->stderr;
unlike $bool->stderr, qr/didn't install/, "not as a failed install";
unlike $bool->stderr, qr/caravan add/, "no hint to caravan add: the project's versions aren't the conflict";

# the hint: after a conflict with the project's versions, and nothing else
$bool->run("run", "--with", "Caravan::Test::Bool>=3", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/== 2 +the project's cpanfile\.snapshot \(Caravan-Test-Bool-2\)/, "a conflict with the project's version" or diag $bool->stderr;
like $bool->stderr, qr/to let them change, add the module to the project with `caravan add`/, "says how to let it change";
$bool->run("run", "--with", "Caravan::Test::Nowhere", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/Caravan::Test::Nowhere isn't on/, "a module no index has" or diag $bool->stderr;
unlike $bool->stderr, qr/caravan add/, "has no hint to caravan add";

# a perl --with asks for: the extra's requirement, not the cpanfile's or CARAVAN_PERL's
$bool->run("run", "--with", "perl>=5.999", "-e", 1);
isnt $bool->exit_code, 0;
like $bool->stderr, qr/^error: --with perl>=5\.999 needs perl >= 5\.999, and the project's perl is \S+/m, "the extra's requirement on perl" or diag $bool->stderr;
unlike $bool->stderr, qr/CARAVAN_PERL|cpanfile requires/, "not CARAVAN_PERL's or the cpanfile's";
unlike $bool->stderr, qr/caravan add/, "and no hint to caravan add";
my $outside = cli(clean => 1);
$outside->run("run", "--with", "perl>=5.999", "-e", 1);
isnt $outside->exit_code, 0;
like $outside->stderr, qr/^error: --with perl>=5\.999 needs perl >= 5\.999, and the script runs with perl \S+/m, "outside a project too" or diag $outside->stderr;
unlike $outside->stderr, qr/CARAVAN_PERL|cpanfile requires/;

# the other way: the project declares the package, the extra has its file
my $ser = cli(clean => 1);
$ser->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Ser';\n");
$ser->run_ok("install");
$snapshot = $ser->dir->child("cpanfile.snapshot")->slurp;
like $snapshot, qr/Caravan-Test-Ser-1\n.*?provides:\n(?: +\S+ \S+\n)*? +Caravan::Test::Bool::Boolean 1\n/s, "the project's snapshot has the package in Caravan-Test-Ser-1";
$ser->run("run", "--with", "Caravan::Test::Bool", "-e", $both);
is $ser->exit_code, 0, "an extra with the file of a package the project declares installs" or diag $ser->stderr;
is $ser->stdout, "ok\n", "and runs with both";
is $ser->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the project asks for the shared package itself: its dist provides it, not the extra that
# declares it at another version
my $direct = cli(clean => 1);
$direct->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Bool::Boolean';\n");
$direct->run_ok("install");
$snapshot = $direct->dir->child("cpanfile.snapshot")->slurp;
$direct->run("run", "--with", "Caravan::Test::Ser2", "-e", 'require Caravan::Test::Ser2; require Caravan::Test::Bool::Boolean; print "ok\n"');
is $direct->exit_code, 0, "an extra that declares the package the project asks for installs" or diag $direct->stderr;
is $direct->stdout, "ok\n", "and runs with both";
is $direct->dir->child("cpanfile.snapshot")->slurp, $snapshot, "the snapshot is as it was";

# the project has Caravan-Test-Bool only to build a dist: it's not on @INC, so it hides nothing
my $tool = cli(clean => 1);
$tool->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Tool';\n");
$tool->run_ok("install");
like $tool->dir->child("cpanfile.snapshot")->slurp, qr/Caravan-Test-Bool-2/, "the snapshot has the build-only dist";
$tool->run("run", "--with", "Caravan::Test::Hide", "-e", 'require Caravan::Test::Hide; print "ok\n"');
is $tool->exit_code, 0, "an extra with a file of a dist the project only builds with installs" or diag $tool->stderr;
is $tool->stdout, "ok\n";
$tool->run("run", "--with", "Caravan::Test::Ser", "-e", 'require Caravan::Test::Ser; print "ok\n"');
is $tool->exit_code, 0, "and one that declares its package" or diag $tool->stderr;

done_testing;
